//! `bsctl agents` — the agent-session surface. `agents set` is the
//! hook-event endpoint the harness configs call (hook-event JSON on stdin),
//! mirroring claude-ws-status.sh verb-for-verb; `agents get` is the
//! readable query over the same state. A hook must NEVER block or error
//! loudly, so every `set` failure path is silent and the exit code is
//! always 0: bad JSON on stdin is an empty payload, a missing transcript is
//! an empty title, hyprctl being absent (or no owning window) means "write
//! nothing". `--kind` is mandatory — a kindless call is a silent no-op (an
//! outdated caller must stop updating, not guess a harness).

use std::env;
use std::fs;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::{ipc, proto, sessions, sys};

/// Tolerantly parse everything after `agents set`: `--kind <k>`/`--kind=<k>`,
/// an optional `--session-id <s>`/`--session-id=<s>` override, and the first
/// remaining token as the verb. Parsed HERE, not by clap: a valueless
/// `--kind` (a miswired hook command) must exit 0 silently like every other
/// hook malformation, and a clap `--kind <k>` option errors loudly (exit 2 +
/// stderr) when the value is missing — there is no clap configuration that
/// keeps a required-value option silent. So clap hands the raw tokens
/// through and the tolerant parse lives with the rest of the endpoint's
/// tolerance. `--kind` is MANDATORY (no default): an absent/valueless/empty
/// kind makes the whole call a silent no-op, so an outdated kindless caller
/// simply stops updating — the visible symptom that says "rewire me"
/// without ever breaking a hook. A trailing valueless flag swallows only its
/// own value slot; flag-shaped junk falls into the verb slot and dies as an
/// unknown verb, silently.
fn parse_args(args: &[String]) -> (String, String, Option<&str>) {
    let mut kind = String::new();
    let mut session = String::new();
    let mut verb: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--kind" {
            kind = args.get(i + 1).cloned().unwrap_or_default();
            i += 2;
        } else if let Some(v) = a.strip_prefix("--kind=") {
            kind = v.to_string();
            i += 1;
        } else if a == "--session-id" {
            session = args.get(i + 1).cloned().unwrap_or_default();
            i += 2;
        } else if let Some(v) = a.strip_prefix("--session-id=") {
            session = v.to_string();
            i += 1;
        } else {
            if verb.is_none() {
                verb = Some(a);
            }
            i += 1;
        }
    }
    (kind, session, verb)
}

/// Dispatch an `agents set` call: `args` is everything after `set` (the
/// mandatory `--kind`, the verb, the optional `--session-id` override);
/// `argv` is everything after the binary name and is only used for the
/// optional debug log line.
pub fn set(args: &[String], argv: &[String]) -> i32 {
    let (kind, session, verb) = parse_args(args);
    let Some(verb) = verb.filter(|v| !v.is_empty()) else {
        return 0; // the reference exits before even creating the state dir
    };
    if kind.is_empty() {
        return 0; // kindless caller = outdated wiring: write NOTHING, silently
    }
    let dir = sys::state_dir();
    let _ = fs::create_dir_all(&dir);

    let mut input = Vec::new();
    let _ = io::stdin().read_to_end(&mut input);

    if env::var_os("CLAUDE_WS_DEBUG").is_some_and(|v| !v.is_empty()) {
        debug_log(&dir, argv, &input);
    }

    // The argv override outranks the payload's session key everywhere a
    // session id is derived — the payload stays the normal source (harness
    // hooks deliver ids inside the event JSON, not on argv).
    let over = (!session.is_empty()).then_some(session.as_str());
    match verb {
        "subagent-start" => agent_start(&dir, &input, over),
        "subagent-stop" => agent_stop(&dir, &input, over),
        "waiting" | "thinking" | "tooling" | "clear" => {
            session_verb(&dir, verb, &input, &kind, over)
        }
        _ => {} // unknown verbs are ignored, exit 0
    }
    0
}

/// Append `=== <ts> argv: ...` + the raw stdin payload to <dir>/debug.log.
fn debug_log(dir: &Path, argv: &[String], input: &[u8]) {
    let Ok(mut f) = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("debug.log"))
    else {
        return;
    };
    let _ = writeln!(f, "=== {} argv: {}", sys::debug_ts(), argv.join(" "));
    let _ = f.write_all(input);
    let _ = f.write_all(b"\n");
}

/// subagent-start: write one subagent marker (fast path: no hyprctl). If
/// the payload lacks description or agent_type, fall back to the subagent's
/// meta.json next to the transcript.
fn agent_start(dir: &Path, input: &[u8], over: Option<&str>) {
    let d = proto::parse_payload(input);
    let aid = proto::field(&d, "agent_id");
    if aid.is_empty() {
        return;
    }
    let sid = over
        .map(str::to_string)
        .unwrap_or_else(|| proto::session_id(&d));
    let mut atype = proto::field(&d, "agent_type");
    let mut desc = proto::field(&d, "description");
    if desc.is_empty() || atype.is_empty() {
        read_meta_fallback(&d, &sid, &aid, &mut desc, &mut atype);
    }
    let _ = sys::atomic_write_json(
        dir,
        &format!("{sid}.{aid}"),
        &proto::marker_record(&atype, &desc),
    );
}

/// subagent-stop: remove that subagent marker.
fn agent_stop(dir: &Path, input: &[u8], over: Option<&str>) {
    let d = proto::parse_payload(input);
    let aid = proto::field(&d, "agent_id");
    if aid.is_empty() {
        return;
    }
    let sid = over
        .map(str::to_string)
        .unwrap_or_else(|| proto::session_id(&d));
    let _ = fs::remove_file(dir.join(format!("{sid}.{aid}")));
}

/// waiting/thinking/tooling/clear — the session-status verbs. `kind` is the
/// harness discriminator from the mandatory `--kind`; it lands in the
/// session record only — markers carry no kind (sub-agents inherit their
/// session's kind in the widget).
fn session_verb(dir: &Path, verb: &str, input: &[u8], kind: &str, over: Option<&str>) {
    let d = proto::parse_payload(input);
    // No session key -> silent no-op. Falling back to a "default" session
    // file here would FABRICATE a session: its pid would be whatever claude
    // process is our ancestor, so the scan could never sweep it while that
    // process lives (observed live 2026-07-02 — a payload-less test
    // invocation planted a phantom bot on the bar). The "default" fallback
    // survives only in the marker names of agent-start/agent-stop, where an
    // orphan is swept by the next scan. The key is session_id, or agy's
    // camelCase conversationId (proto::session_key).
    let sid = over
        .map(str::to_string)
        .unwrap_or_else(|| proto::session_key(&d));
    if sid.is_empty() {
        return;
    }
    let tpath = proto::field(&d, "transcript_path");

    // Subagent-context events carry agent_id (Pre/PostToolUse fired from
    // inside a subagent). Refresh that marker: bump mtime if it exists,
    // recreate if missing. This keeps the poll side's kill-leak GC safe — a
    // LIVE agent keeps its marker fresh via its own tool calls, while a
    // killed agent (which fires no SubagentStop) goes permanently stale.
    let aid = proto::field(&d, "agent_id");
    if !aid.is_empty() {
        let mp = dir.join(format!("{sid}.{aid}"));
        if mp.exists() {
            let _ = sys::touch_now(&mp);
            heal_marker(dir, &d, &sid, &aid, &mp);
        } else {
            let mut atype = proto::field(&d, "agent_type");
            // NB: unlike agent-start, the reference does NOT read description
            // from tool payloads here — it comes from meta.json or stays "".
            let mut desc = String::new();
            read_meta_fallback(&d, &sid, &aid, &mut desc, &mut atype);
            let _ = sys::atomic_write_json(
                dir,
                &format!("{sid}.{aid}"),
                &proto::marker_record(&atype, &desc),
            );
        }
    }

    if verb == "clear" {
        clear_session(dir, &sid);
        return;
    }

    let (pids, harness_pid) = sys::ancestor_chain(kind);
    // Harnesses without a terminal of their own (see [`terminal_of`]):
    // not an agent at all -> drop any record and stop; a background
    // session -> tracked WITHOUT a workspace, window or kitty route (it
    // inherited the launching terminal's environment and, until
    // reparented, its ancestry — neither is where it runs).
    let terminal = harness_pid.map_or(Terminal::Own, terminal_of);
    if terminal == Terminal::NotAnAgent {
        clear_session(dir, &sid);
        return;
    }
    // Fall back to our immediate parent so the pid field is never omitted.
    let pid = harness_pid.unwrap_or_else(|| std::os::unix::process::parent_id() as i64);

    // compositor boundary: no owning workspace -> exit silently, write
    // nothing. The window address and terminal pid ride the same clients
    // row (best-effort — the address upgrades focus-by-session from
    // workspace to window; term_pid is the terminal owning the window).
    let (ws, win, term_pid, route) = if terminal == Terminal::Background {
        (None, None, None, None)
    } else {
        let Some((ws, win, term_pid)) = ipc::client_for_pids(&pids) else {
            return;
        };
        (Some(ws), win, term_pid, kitty_route_from_env())
    };

    // Title precedence (proto::derive_title), kind-agnostic: transcript
    // ai-title (empty for harnesses without one, e.g. Codex) -> derived from
    // the payload's prompt+cwd (Codex UserPromptSubmit) -> sticky: whatever
    // title the session file already carries -> "".
    let mut transcript_title = String::new();
    if !tpath.is_empty()
        && Path::new(&tpath).is_file()
        && let Ok(bytes) = fs::read(&tpath)
    {
        transcript_title = proto::title_from_transcript(&String::from_utf8_lossy(&bytes));
    }
    let prompt_title =
        proto::title_from_prompt(&proto::field(&d, "cwd"), &proto::field(&d, "prompt"));
    let title = proto::derive_title(&transcript_title, &prompt_title, &existing_title(dir, &sid));
    let _ = write_session_routed(
        dir,
        &sid,
        verb,
        &title,
        ws,
        win.as_deref(),
        pid,
        term_pid,
        kind,
        route,
    );
}

/// Where a harness process runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Terminal {
    /// In a terminal window: the normal, placed session.
    Own,
    /// A real session with no window: Claude Code's background sessions
    /// (run by its `--bg-pty-host`). Tracked without a workspace.
    Background,
    /// Not a session the human works with: a GUI-serving server (Codex's
    /// `app-server` — the ChatGPT app's and editor extensions' embedded
    /// Codex) or Claude Code's pre-warmed `bg-spare`.
    NotAnAgent,
}

/// Classify a harness by its argv and its parent's (a background session
/// is the child of Claude Code's pty host).
fn terminal_of(pid: i64) -> Terminal {
    let own = sys::proc_argv(pid).unwrap_or_default();
    if is_gui_server(&own) || is_background_daemon(&own) {
        return Terminal::NotAnAgent;
    }
    let parent = sys::proc_info(pid)
        .and_then(|(ppid, _)| sys::proc_argv(ppid))
        .unwrap_or_default();
    if is_background_daemon(&parent) {
        Terminal::Background
    } else {
        Terminal::Own
    }
}

/// Claude Code's background service: a pre-warmed spare (`claude bg-spare`)
/// or the pty host that runs background sessions (`--bg-pty-host`).
fn is_background_daemon(argv: &[String]) -> bool {
    argv.iter()
        .skip(1)
        .any(|a| a == "bg-spare" || a == "--bg-spare" || a == "bg-pty-host" || a == "--bg-pty-host")
}

/// Is this harness argv a GUI-serving server rather than a terminal
/// session? Codex's `app-server` subcommand, after any global flags.
fn is_gui_server(argv: &[String]) -> bool {
    argv.iter()
        .skip(1)
        .find(|a| !a.starts_with('-') && !argv_is_flag_value(argv, a))
        .is_some_and(|a| a == "app-server")
}

/// Is `a` the value of a preceding value-taking flag (`-c key=val`)?
fn argv_is_flag_value(argv: &[String], a: &String) -> bool {
    let i = argv.iter().position(|x| std::ptr::eq(x, a)).unwrap_or(0);
    i > 0
        && matches!(
            argv[i - 1].as_str(),
            "-c" | "--config" | "-p" | "--profile" | "-C" | "--cd" | "-m" | "--model"
        )
}

/// The kitty route for THIS process's terminal window, from the variables
/// kitty exports into every child (inherited by the harness and its
/// hooks): `{"to": KITTY_LISTEN_ON, "window": KITTY_WINDOW_ID}`. None
/// outside kitty or without remote control listening. This is what makes
/// `agents send` exact when one kitty process serves many windows (always
/// on macOS; on Linux too with `--single-instance`).
pub fn kitty_route_from_env() -> Option<Value> {
    let to = std::env::var("KITTY_LISTEN_ON")
        .ok()
        .filter(|s| !s.is_empty())?;
    let window: i64 = std::env::var("KITTY_WINDOW_ID").ok()?.parse().ok()?;
    Some(json!({"to": to, "window": window}))
}

/// The sticky-title source: the session file's current title, "" when the
/// file is missing/unparseable (first event of a session).
fn existing_title(dir: &Path, sid: &str) -> String {
    fs::read(dir.join(sid))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .map(|v| proto::field(&v, "title"))
        .unwrap_or_default()
}

/// The testable end of the session write path: everything hyprctl/proc
/// derived arrives as plain values (`ws`/`win`/`term_pid` from
/// client_for_pids, `pid` from ancestor_chain), so tests can exercise the
/// write without a compositor.
#[allow(clippy::too_many_arguments)]
pub fn write_session(
    dir: &Path,
    sid: &str,
    status: &str,
    title: &str,
    ws: i64,
    win: Option<&str>,
    pid: i64,
    term_pid: Option<i64>,
    kind: &str,
) -> io::Result<()> {
    write_session_routed(
        dir,
        sid,
        status,
        title,
        Some(ws),
        win,
        pid,
        term_pid,
        kind,
        None,
    )
}

/// [`write_session`] plus the session's kitty route (see
/// [`kitty_route_from_env`]), stored as the record's private `kitty` key —
/// never published by `agents get`/`status`.
#[allow(clippy::too_many_arguments)]
pub fn write_session_routed(
    dir: &Path,
    sid: &str,
    status: &str,
    title: &str,
    ws: Option<i64>,
    win: Option<&str>,
    pid: i64,
    term_pid: Option<i64>,
    kind: &str,
    kitty: Option<Value>,
) -> io::Result<()> {
    let mut rec = proto::session_record(ws, win, status, title, pid, term_pid, kind);
    if let (Some(k), Some(obj)) = (kitty, rec.as_object_mut()) {
        obj.insert("kitty".into(), k);
    }
    sys::atomic_write_json(dir, sid, &rec)
}

/// `rm -f <dir>/<sid> <dir>/<sid>.*` — the session file and all its markers.
/// In-flight temp files start with "." so the prefix sweep never eats them.
fn clear_session(dir: &Path, sid: &str) {
    let _ = fs::remove_file(dir.join(sid));
    let prefix = format!("{sid}.");
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

/// Self-heal a marker with empty type/description (bsctl addition, not in the
/// sh reference): SubagentStart can fire before the agent's meta.json exists
/// (observed live 2026-07-03), leaving a marker with "" fields the touch-only
/// refresh would preserve forever. On tool-call refreshes, refill empty
/// fields from the payload's agent_type + the (by now written) meta.json and
/// rewrite only if something was gained.
fn heal_marker(dir: &Path, d: &Value, sid: &str, aid: &str, mp: &Path) {
    let Some(m) = fs::read(mp)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    else {
        return;
    };
    let mut atype = proto::field(&m, "type");
    let mut desc = proto::field(&m, "description");
    if !atype.is_empty() && !desc.is_empty() {
        return;
    }
    let before = (atype.clone(), desc.clone());
    if atype.is_empty() {
        atype = proto::field(d, "agent_type");
    }
    read_meta_fallback(d, sid, aid, &mut desc, &mut atype);
    if (atype.clone(), desc.clone()) != before {
        let _ = sys::atomic_write_json(
            dir,
            &format!("{sid}.{aid}"),
            &proto::marker_record(&atype, &desc),
        );
    }
}

/// Shared meta.json fallback:
/// `dirname(transcript_path)/<sid>/subagents/agent-<aid>.meta.json`,
/// filling only the still-empty fields (description / agentType).
fn read_meta_fallback(d: &Value, sid: &str, aid: &str, desc: &mut String, atype: &mut String) {
    let tp = proto::field(d, "transcript_path");
    if tp.is_empty() {
        return;
    }
    let path = proto::meta_json_path(&tp, sid, aid);
    let Ok(bytes) = fs::read(&path) else { return };
    let Ok(meta) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    proto::apply_meta_fallback(&meta, desc, atype);
}

/// The scan records remapped to the published schema, filtered: the on-disk
/// `sid`/`agents` spellings become `session`/`subagents`. Pure — `status`
/// builds its agents section from the same rows, so the two surfaces can
/// never drift.
pub fn agent_rows(recs: Vec<Value>, kind: Option<&str>, session: Option<&str>) -> Vec<Value> {
    // The Switchboard name, joined here so a human surface can match the
    // public comms identities (`comms.agents`/`links`, which carry no
    // session id) to agent rows — the team board draws links between them.
    let names = crate::comms::names_by_session();
    recs.into_iter()
        .filter(|r| kind.is_none_or(|k| proto::field(r, "kind") == k))
        .filter(|r| session.is_none_or(|s| proto::field(r, "sid") == s))
        .map(|r| {
            json!({
                "session": r.get("sid").cloned().unwrap_or(Value::Null),
                "kind": r.get("kind").cloned().unwrap_or(Value::Null),
                "status": r.get("status").cloned().unwrap_or(Value::Null),
                "ws": r.get("ws").cloned().unwrap_or(Value::Null),
                "win": r.get("win").cloned().unwrap_or(Value::Null),
                // pid = the harness process; term_pid = the terminal owning
                // its window (kitty). Both null when unresolved.
                "pid": r.get("pid").cloned().unwrap_or(Value::Null),
                "term_pid": r.get("term_pid").cloned().unwrap_or(Value::Null),
                "title": r.get("title").cloned().unwrap_or(Value::Null),
                "name": r
                    .get("sid")
                    .and_then(Value::as_str)
                    .and_then(|s| names.get(s))
                    .map_or(Value::Null, |n| json!(n)),
                "subagents": r.get("agents").cloned().unwrap_or_else(|| json!([])),
            })
        })
        .collect()
}

/// One `agents get` result as its JSON line — the streaming form re-runs
/// exactly this (an empty state dir is an honest `[]`, so it never fails).
pub fn get_json(kind: Option<&str>, session: Option<&str>) -> String {
    let recs = sessions::scan_live();
    Value::Array(agent_rows(recs, kind, session)).to_string()
}

/// `agents get [--kind K] [--session-id S] [--format json]` — the readable
/// query over the session state, sweeping exactly like the scan it wraps
/// (dead pids, orphan/stale markers). Empty results print nothing, not a
/// lonely header.
pub fn get(kind: Option<&str>, session: Option<&str>, json_out: bool) -> i32 {
    if json_out {
        println!("{}", get_json(kind, session));
    } else {
        print!("{}", get_text(kind, session));
    }
    0
}

/// `agents send --session-id S [--submit] [--force]` — type text (read from
/// stdin) into a session's terminal. This is the human write-path behind the
/// Deck: it is a `bsctl` verb only, deliberately NOT an MCP tool, so no harness
/// can drive it — the human answers or nudges a session from the bar or the
/// CLI. Routing needs no window scan. Preferred: the route the hook recorded
/// from kitty's own environment — the listen address plus the kitty window
/// id, sent with `--match id:<window>`, exact even when one kitty process
/// serves many windows (macOS always does). Fallback (records written
/// before routes existed, or a kitty without KITTY_LISTEN_ON): each kitty
/// window as its own process listening on `unix:/tmp/kitty-<its pid>`
/// (kitty.conf), so `term_pid` IS the socket. Unlike the `set` hook this is loud: every miss is a nonzero exit
/// with a reason on stderr (fail-loud, not hook silence). The text is STAGED
/// unsent by default; `--submit` appends the Enter that submits it — the
/// conservative default until the paste/submit behaviour is proven against
/// each harness's own input box, not just a shell. The status gate refuses a
/// non-idle session (mid-turn keystrokes interleave with the agent's own
/// output) unless `--force` is given.
pub fn send(session_id: &str, submit: bool, force: bool) -> i32 {
    let mut text = Vec::new();
    let _ = io::stdin().read_to_end(&mut text);
    send_text(session_id, &text, submit, force)
}

/// The core of [`send`] with the text supplied directly rather than read from
/// stdin — so in-process callers (the `asks wake` verb composes a fixed
/// wakeup line) reuse the exact lookup, status gate, socket resolution and
/// spawn without round-tripping through a pipe. `submit` sends the Enter as a
/// SEPARATE, delayed keystroke (a CR in the same burst is racy — see below).
pub fn send_text(session_id: &str, text: &[u8], submit: bool, force: bool) -> i32 {
    let recs = sessions::scan_live();
    let Some(rec) = recs.iter().find(|r| proto::field(r, "sid") == session_id) else {
        eprintln!("bsctl: no live session {session_id}");
        return 1;
    };
    let status = proto::field(rec, "status");
    if !force && status != "waiting" {
        eprintln!(
            "bsctl: session {session_id} is '{status}', not idle — pass --force to send anyway"
        );
        return 1;
    }
    let (to, matcher) = match kitty_route(rec) {
        Ok(r) => r,
        Err(msg) => {
            eprintln!("bsctl: {msg} for session {session_id}");
            return 1;
        }
    };

    // Send the text, then — when submitting — a SEPARATE Enter after a short
    // beat. A CR appended to the SAME burst is racy: Claude Code's TUI paste
    // detection folds a trailing CR into the pasted text as a literal newline
    // instead of a submit about as often as not (observed live 2026-07-05 —
    // identical bytes submitted one run, newlined the next). A lone CR arriving
    // after the burst has settled reads as Enter deterministically.
    if kitty_send_text(&to, matcher.as_deref(), text) != 0 {
        return 1; // error already reported
    }
    if submit {
        std::thread::sleep(std::time::Duration::from_millis(150));
        return kitty_send_text(&to, matcher.as_deref(), b"\r");
    }
    0
}

/// Resolve a session record to (kitty `--to` address, optional `--match`).
/// The recorded route wins; a `unix:` path that no longer exists is a stale
/// route (kitty restarted) and falls through to the per-pid socket. Abstract
/// (`unix:@…`) and tcp addresses can't be checked and are trusted.
pub fn kitty_route(rec: &Value) -> Result<(String, Option<String>), String> {
    if let Some(k) = rec.get("kitty")
        && let (Some(to), Some(win)) = (
            k.get("to").and_then(Value::as_str),
            k.get("window").and_then(Value::as_i64),
        )
    {
        let live = match to.strip_prefix("unix:") {
            Some(p) if !p.starts_with('@') => Path::new(p).exists(),
            _ => true,
        };
        if live {
            return Ok((to.to_string(), Some(format!("id:{win}"))));
        }
    }
    let Some(term_pid) = rec.get("term_pid").and_then(proto::py_int) else {
        return Err("no kitty route and no terminal pid (no owning window)".into());
    };
    let sock = format!("/tmp/kitty-{term_pid}");
    if !Path::new(&sock).exists() {
        return Err(format!(
            "no kitty control socket at {sock} — relaunch its window (remote control \
             attaches per-window), or it isn't a kitty terminal"
        ));
    }
    Ok((format!("unix:{sock}"), None))
}

/// Pipe `bytes` to `kitty @ --to <to> send-text [--match <m>] --stdin`.
/// `kitty @` ships with (and speaks the protocol of) the running kitty — the
/// version-matched fallback logic ipc.rs uses for hyprctl. `--match` pins
/// the window when the socket serves several. Nonzero + stderr on any
/// spawn/exec failure.
fn kitty_send_text(to: &str, matcher: Option<&str>, bytes: &[u8]) -> i32 {
    let mut args = vec!["@", "--to", to, "send-text"];
    if let Some(m) = matcher {
        args.extend(["--match", m]);
    }
    args.push("--stdin");
    let mut child = match Command::new(sys::tool("kitty"))
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("bsctl: cannot run kitty: {e}");
            return 1;
        }
    };
    if let Some(mut si) = child.stdin.take() {
        let _ = si.write_all(bytes);
    } // drop closes stdin -> kitten sends and exits
    match child.wait_with_output() {
        Ok(o) if o.status.success() => 0,
        Ok(o) => {
            eprint!(
                "bsctl: kitty send-text failed: {}",
                String::from_utf8_lossy(&o.stderr)
            );
            1
        }
        Err(e) => {
            eprintln!("bsctl: kitty send-text failed: {e}");
            1
        }
    }
}

/// One `agents get` text result — the table (newline-terminated), or ""
/// for no sessions. Shared by the one-shot form and its `--stream` text
/// framing; like [`get_json`], it never fails.
pub fn get_text(kind: Option<&str>, session: Option<&str>) -> String {
    let recs = sessions::scan_live();
    let rows = agent_rows(recs, kind, session);
    if rows.is_empty() {
        return String::new();
    }
    proto::render_table(&AGENT_HEADERS, &agent_cells(&rows)) + "\n"
}

/// The agents table's shape, shared with `status`'s agents section. The
/// identifying-but-long SESSION uuid sits last so the columns eyes actually
/// scan (kind/status/where/title) come first. `pid`/`term_pid` are
/// deliberately JSON-only: they are machine data (scripting, signalling a
/// process), and two numeric columns would only clutter a human glance.
pub const AGENT_HEADERS: [&str; 6] = ["KIND", "STATUS", "WS", "SUBAGENTS", "TITLE", "SESSION"];

/// [`AGENT_HEADERS`]'s cells for one set of published rows (SUBAGENTS empty
/// at zero — most sessions run none).
pub fn agent_cells(rows: &[Value]) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| {
            let subs = r["subagents"].as_array().map_or(0, Vec::len);
            vec![
                proto::field(r, "kind"),
                proto::field(r, "status"),
                r.get("ws")
                    .and_then(Value::as_i64)
                    .map(|w| w.to_string())
                    .unwrap_or_default(),
                if subs == 0 {
                    String::new()
                } else {
                    subs.to_string()
                },
                proto::field(r, "title"),
                proto::field(r, "session"),
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gui_server_detection() {
        let v = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert!(is_gui_server(&v(&[
            "codex",
            "-c",
            "features.x=true",
            "app-server",
            "--analytics-default-enabled"
        ])));
        assert!(is_gui_server(&v(&["/x/codex", "app-server"])));
        assert!(!is_gui_server(&v(&["codex"])));
        assert!(!is_gui_server(&v(&["codex", "--no-daemon"])));
        assert!(!is_gui_server(&v(&["codex", "exec", "app-server"]))); // a prompt, not the subcommand
        assert!(!is_gui_server(&v(&["codex", "-c", "app-server"]))); // a flag value
        assert!(!is_gui_server(&v(&["claude", "--resume"])));
        // Claude Code's background service: the spare, and the pty host
        // that parents a background session
        assert!(is_background_daemon(&v(&[
            "claude",
            "bg-spare",
            "--bg-spare",
            "/tmp/x.sock"
        ])));
        assert!(is_background_daemon(&v(&[
            "/x/claude",
            "--bg-pty-host",
            "/tmp/p.sock",
            "216",
            "75"
        ])));
        assert!(is_background_daemon(&v(&[
            "claude",
            "bg-pty-host",
            "--bg-pty-host",
            "/tmp/p.sock"
        ])));
        assert!(!is_background_daemon(&v(&["claude", "--resume", "abc"])));
        assert!(!is_background_daemon(&v(&[
            "claude",
            "--session-id",
            "x",
            "--agent",
            "claude"
        ])));
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn arg_parse_is_tolerant() {
        let p = |v: &[&str]| {
            let a = s(v);
            let (k, sid, verb) = parse_args(&a);
            (k, sid, verb.map(str::to_string))
        };
        assert_eq!(
            p(&["waiting"]),
            ("".into(), "".into(), Some("waiting".to_string()))
        );
        assert_eq!(
            p(&["--kind", "codex", "tooling"]),
            ("codex".into(), "".into(), Some("tooling".to_string()))
        );
        assert_eq!(
            p(&["--kind=codex", "tooling"]),
            ("codex".into(), "".into(), Some("tooling".to_string()))
        );
        // valueless --kind swallows the verb slot -> silent no-op upstream
        assert_eq!(p(&["--kind"]), ("".into(), "".into(), None));
        // --kind with a value but no verb -> no verb, still silent
        assert_eq!(p(&["--kind", "codex"]), ("codex".into(), "".into(), None));
        // empty kind value -> kindless -> silent no-op upstream (kind is
        // mandatory; there is no default)
        assert_eq!(
            p(&["--kind=", "waiting"]),
            ("".into(), "".into(), Some("waiting".to_string()))
        );
        // flag-shaped junk is just an unknown verb
        assert_eq!(
            p(&["--bogus"]),
            ("".into(), "".into(), Some("--bogus".to_string()))
        );
        assert_eq!(parse_args(&[]), ("".into(), "".into(), None));
        // the --session-id override parses in any position, both spellings
        assert_eq!(
            p(&["--kind", "codex", "waiting", "--session-id", "sx"]),
            ("codex".into(), "sx".into(), Some("waiting".to_string()))
        );
        assert_eq!(
            p(&["--session-id=sx", "--kind=codex", "clear"]),
            ("codex".into(), "sx".into(), Some("clear".to_string()))
        );
        // a valueless --session-id swallows only its own slot
        assert_eq!(
            p(&["--kind", "codex", "waiting", "--session-id"]),
            ("codex".into(), "".into(), Some("waiting".to_string()))
        );
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;

    #[test]
    fn recorded_route_wins_and_stale_unix_paths_fall_back() {
        let live = std::env::temp_dir().join(format!("bsctl-kroute-{}", std::process::id()));
        fs::write(&live, "").unwrap();
        let rec = json!({"kitty": {"to": format!("unix:{}", live.display()), "window": 7}, "term_pid": 1});
        assert_eq!(
            kitty_route(&rec),
            Ok((format!("unix:{}", live.display()), Some("id:7".into())))
        );
        // abstract socket: trusted without a filesystem check
        let rec = json!({"kitty": {"to": "unix:@kitty-9", "window": 3}});
        assert_eq!(
            kitty_route(&rec),
            Ok(("unix:@kitty-9".into(), Some("id:3".into())))
        );
        // stale path, no per-pid socket either -> loud error
        let rec = json!({"kitty": {"to": "unix:/nonexistent/kitty", "window": 3}, "term_pid": 999_999_999});
        assert!(kitty_route(&rec).is_err());
        // no route, no term_pid
        assert!(kitty_route(&json!({})).is_err());
        let _ = fs::remove_file(&live);
    }
}
