//! bsctl — battlestation repo control tool.
//!
//! Owns the desktop's stateful protocols (AGENTS.md ownership rule: bsctl
//! owns stateful protocols and JSON-heavy logic; shell owns glue and
//! recovery). This header is the durable home of those protocol contracts.
//! bsctl is both sides of every one of them: the only WRITER of its state
//! files, and the query/stream surface everything else reads through —
//! nothing but bsctl touches the files underneath.
//!
//! # Nomenclature
//!
//! Four coordinate systems, kept distinct by flag name everywhere:
//!
//! - `bs-id` — battlespace id: the 1-based position in the resolved map
//!   (what SUPER+N means). Battlespaces are the display-layer remap of
//!   workspaces; reordering pills renumbers battlespaces, never workspaces.
//! - `ws-id` — the Hyprland workspace id: immutable, stable across
//!   reorders (what scripts and preferences mean).
//! - `display-id` — 1-based over the ENABLED outputs sorted by (x, y),
//!   leftmost first (ties break by name, so the numbering is
//!   deterministic). A pure remap: it renumbers when outputs come and go.
//! - `display-name` — the compositor's output name (`eDP-1`). The only
//!   way to address an ABSENT display (an unplugged output has no id).
//!
//! Selector flags say which system they speak (`--bs-id`, `--bs-rel`,
//! `--ws-id`, `--display-id`, `--display-name`); anything read-shaped takes
//! `--format text|json` and the queries that serve subscribers take
//! `--stream` (json only — see "Streaming").
//!
//! # Agent sessions (`bsctl agents set` / `bsctl agents get`)
//!
//! Tracks each agent-harness instance's status for the Noctalia
//! battlestation-workspaces widget. Multi-harness by construction: ONE flat
//! dir holds sessions from ANY harness, discriminated per session by
//! `kind`. State lives as small JSON files in
//! `<runtime-dir>/battlestation-ws/`, where `<runtime-dir>` is
//! [`sys::runtime_dir`]: `$XDG_RUNTIME_DIR`, else a per-user dir derived
//! without the environment (Linux `/run/user/<uid>`; macOS the
//! `confstr(_CS_DARWIN_USER_TEMP_DIR)` dir), else `/tmp`. Every
//! `${XDG_RUNTIME_DIR:-…}` path below means this resolver:
//!
//! - `<session_id>` — one file per live session:
//!   `{"ws": <int>, "win": "<addr>"|null, "status":
//!     "waiting"|"thinking"|"tooling", "kind": "<harness>",
//!     "title": "<aiTitle>", "pid": <int>, "term_pid": <int>|null,
//!     "kitty": {"to": "<listen addr>", "window": <int>}}` (`kitty` only
//!   when the hook ran inside kitty with remote control listening — taken
//!   from the `KITTY_LISTEN_ON`/`KITTY_WINDOW_ID` kitty exports into every
//!   child; private routing data, never published).
//!   `ws` is the Hyprland workspace id owning the session's terminal window
//!   (found by walking the process ancestors — [`sys::proc_info`]: /proc
//!   on Linux, libproc on macOS — against `hyprctl clients -j`), `win`
//!   is that same clients row's window address (null when the row carried
//!   none), and `term_pid` is that same clients row's OWN pid — the
//!   terminal process owning the window (kitty here), as distinct from the
//!   harness `pid` below (its descendant). All three refresh on every hook
//!   event, so a moved terminal heals on disk; readers don't wait for that —
//!   every live surface (`agents get`, `status`, the Switchboard) reads
//!   through [`sessions::scan_live`], which re-reads `ws` from the window
//!   manager's clients by `win`, so an idle agent's moved terminal shows on
//!   its new workspace at once. `win` is what upgrades
//!   `ws focus --session` from jump-to-workspace to jump-to-window. `pid`
//!   is the HARNESS process — the nearest ancestor whose comm matches the
//!   kind (harness binaries are named after their kind: comm `claude` /
//!   `codex`, both verified live; comm is the kernel's 15-char truncation,
//!   so longer kinds match on their truncation) — and the scan sweeps
//!   session files whose pid is dead. Harnesses without a terminal of their
//!   own are classified by argv ([`sys::proc_argv`]), because, started from
//!   a terminal, they inherit its environment and (until reparented) its
//!   ancestry and would otherwise pin to that window. Not an agent — a
//!   GUI-serving server (Codex's `app-server`: the ChatGPT app's and editor
//!   extensions' embedded Codex) or Claude Code's pre-warmed `bg-spare` —
//!   is not tracked, and any record it has is dropped. A Claude Code
//!   BACKGROUND SESSION (its parent is the `--bg-pty-host`) is a real
//!   agent with no window: it is tracked with `ws`, `win`, `term_pid` and
//!   the kitty route all null, so it can name itself, post asks and use the
//!   Switchboard (its workspace label is "background"), while
//!   window-bound verbs (jump, send-text wake) have nothing to act on. `status` is semantic; mapping states
//!   to colours is the widget's concern. `title` (the bot's hover tooltip)
//!   is kind-agnostic precedence, first non-empty wins: (1) the LAST
//!   `"type":"ai-title"` record in the transcript, whitespace-collapsed to
//!   one line (Claude; harmlessly empty for harnesses without ai-title
//!   records); (2) derived from the payload when it carries `prompt`
//!   (Codex UserPromptSubmit): `basename(cwd): <first non-blank prompt
//!   line>` capped at 60 chars; (3) STICKY — the title already in the
//!   session file, so a title set once persists across events that carry
//!   nothing; (4) "".
//! - `<session_id>.<agent_id>` — one marker per RUNNING subagent:
//!   `{"type": "<agent_type>", "description": "<text>"}`. Markers carry no
//!   `kind` — a subagent inherits its session's kind in the widget.
//!   Marker MTIME is the subagent's start time (shown as elapsed time in
//!   the widget) and is refreshed by the agent's own tool calls, which is
//!   what keeps the scan's GC honest: a live agent's marker never goes
//!   stale, a killed agent's (no SubagentStop fires) does, and is swept
//!   after 30 minutes unless its subagent transcript is still being
//!   written. Session ids are UUIDs and agent ids hex — neither contains a
//!   dot — so splitting a marker name on the FIRST dot is unambiguous.
//!
//! Writers are atomic (temp file + rename in the same dir); temp names are
//! `.<name>.tmp`, and the leading dot is what makes the scan's dotfile skip
//! (and `clear`'s `<sid>.*` sweep) ignore them. `debug.log` (appended when
//! `CLAUDE_WS_DEBUG` is set: argv + raw stdin per call) is diagnostics, not
//! protocol — the scan skips it by name.
//!
//! `agents set --kind <harness> <verb> [--session-id <s>]` is the hook
//! endpoint the harness configs call, hook-event JSON on stdin. It is
//! silent-tolerant BY CONTRACT — always exits 0, even on unknown/missing
//! verbs or a missing/valueless/empty `--kind` — because a harness hook
//! must never block or error loudly; that is why its flags are parsed from
//! raw tokens rather than by clap (a clap required-value option exits 2
//! loudly when the value is missing). `--kind` is MANDATORY with no
//! default: a kindless call is a silent no-op, so an outdated caller
//! visibly stops updating instead of guessing a harness. `--session-id` is
//! an argv override that outranks the payload's session key everywhere one
//! is derived; the payload stays the normal source (harness hooks deliver
//! ids inside the event JSON). The session key is `session_id`, falling
//! back to `conversationId` — Antigravity (`agy`) payloads are protojson
//! camelCase and identify the session by conversationId only (verified
//! against the contract docs embedded in the agy binary). Verbs:
//!
//! - `waiting`/`thinking`/`tooling` — (re)write the session file with that
//!   status; events carrying an agent_id also refresh (or recreate/heal)
//!   that subagent marker. A payload with NO session key (empty/absent/bad
//!   JSON) is a silent no-op for all four session verbs: falling back to a
//!   "default" session file would fabricate a phantom session whose pid is
//!   the caller's own harness ancestor, unsweepable while that process
//!   lives. Only the marker names of subagent-start/subagent-stop keep the
//!   historical "default" sid fallback (an orphan marker is swept by the
//!   next scan).
//! - `clear` — remove the session file AND its subagent markers.
//! - `subagent-start` / `subagent-stop` — write/remove one subagent marker
//!   (fast path: no hyprctl), falling back to the subagent's meta.json
//!   next to the transcript for missing type/description.
//!
//! `agents get [--kind K] [--session-id S] [--format text|json]` is the
//! readable query over the same state, sweeping like every scan (dead
//! pids, orphan and stale markers). Its published schema — `[{session,
//! kind, status, ws, win, pid, term_pid, title, name, subagents: [{id,
//! type, description, started}]}]` — deliberately respells the on-disk
//! `sid`/`agents` keys; `pid` (harness) and `term_pid` (terminal owning
//! the window) are JSON-only, omitted from the human text table as machine
//! data. `name` is the session's Switchboard name (null until the agent
//! calls `set_name`, or the human names it with `comms name --session
//! <id or unique prefix> --name N`, the same uniqueness rule) — joined in so a human surface can match the public
//! comms identities, which carry no session id, to agent rows. The
//! `status` world feed emits the identical rows (shared code, so the
//! two surfaces can never drift).
//!
//! `agents send --session-id S [--submit] [--force]` types text (read from
//! stdin) into a session's terminal — the human write-path behind the Deck,
//! the return channel the read-only queue lacks. It is a `bsctl` verb ONLY,
//! deliberately absent from the MCP tool list, so the write-path stays
//! human-driven (bar/CLI); exposing it to agents later is one tools_json entry
//! plus a consent ask, with no change here. Routing needs no window scan:
//! the record's `kitty` route wins (`--to <listen addr> --match
//! id:<window>` — exact even when ONE kitty process serves many windows,
//! as it always does on macOS); without one (or with a stale `unix:` path)
//! it falls back to `term_pid`, for kitty windows that are their own
//! process listening on `unix:/tmp/kitty-<its pid>` (kitty.conf's
//! `listen_on`/`{kitty_pid}`). Unlike the `set` hook it is LOUD: unknown
//! session, no usable route, absent socket (window predates remote control
//! or isn't kitty), or a non-idle session without
//! `--force` each exit nonzero with a reason. The text is STAGED unsent by
//! default; `--submit` appends the Enter (the conservative default until
//! submit behaviour is proven against each harness's input box, not a shell).
//!
//! # Agent communication (`bsctl comms` / the Switchboard)
//!
//! A private horizontal communication plane beside the Deck's vertical
//! agent↔human queue. The human wires live top-level sessions together; linked
//! agents may then discover and message each other. A link is ALWAYS TWO-WAY
//! and non-transitive. `comms link` / `unlink` address both endpoints by
//! workspace + agent name; they are CLI-only human/widget verbs and are
//! deliberately absent from MCP. Each edge is stored internally once as a
//! lexically sorted pair of private session ids, so duplicate or one-sided
//! grants are impossible. Session ids are never part of the Switchboard's
//! public CLI or MCP contract. Moving or renaming a workspace changes an
//! agent's public address but never the underlying link.
//!
//! State has runtime lifetime in `${XDG_RUNTIME_DIR:-...}/battlestation-comms/`
//! because every record addresses live sessions. `comms.json` is one atomic,
//! flocked store: `{"next_id", "names": {session: name}, "links":
//! [[session, session]], "messages": [{id, from, from_name, from_ws,
//! from_workspace, to, to_name, to_ws, to_workspace, body, created,
//! delivered_at}]}`. The `from_*` and `to_*` fields snapshot both endpoints'
//! `workspace / name` presentation at send time; the session ids remain
//! private routing provenance. `comms get`
//! exposes live public identities, public links and per-agent unread counts,
//! never message bodies. The human-only `comms history` CLI exposes the runtime
//! message log with public endpoint identities, bodies and delivery timestamps;
//! `--tail N` selects the newest N in chronological order and `--stream`
//! re-emits when messages arrive or delivery state changes. Agents can see
//! bodies only through the addressed recipient's identity-bound MCP call or inbox.
//!
//! MCP exposes `set_name` (whitespace-normalized, 40 character cap; returns
//! the caller's public workspace + name identity), `list_peers` (direct live
//! links only; public identities carry no derived label or session id), `send_message`
//! (addresses a peer by workspace + name; 8,000 character cap; store first;
//! rejects missing, ambiguous, unlinked or dead recipients; 50-unread cap per
//! recipient), and `check_messages` (own unread mailbox only; collection stamps
//! `delivered_at`). Claude and Codex also run
//! the silent-tolerant `comms inbox` UserPromptSubmit hook, which collects and
//! injects unread messages automatically. Every delivery is wrapped as
//! peer-provided context and explicitly says it is not human/system authority.
//!
//! WAKE IS A TRIGGER, NOT DELIVERY. After persisting, `send_message` checks the
//! recipient's live status. A `waiting` recipient is nudged through the existing
//! Kitty session route with one fixed submitted line; peer-controlled body text
//! is never typed into another terminal. The resulting UserPromptSubmit runs
//! `comms inbox`, which performs the actual delivery. Thinking/tooling sessions
//! are not interrupted; their mailbox waits for the next turn. Socket-less
//! waiting sessions likewise keep the durable message even when the best-effort
//! wake cannot fire.
//!
//! # The asks queue (`bsctl asks`)
//!
//! Attention requests: agents post asks — questions, review requests,
//! FYIs — into one shared queue and the human triages them from one
//! surface. NAMING: the CLI domain and MCP verbs stay `asks`/`ask`/
//! `notify` (the verb is the strongest possible tool-discovery signal for
//! an agent); the human-facing surface — the bar panel/badge — is branded
//! "the Deck", and the MCP tool descriptions + harness norms teach that
//! name so "report via the Deck" maps to posting here. The store is the
//! SOURCE OF TRUTH and RPCs are ephemeral: an
//! ask outlives any connection (the stage-2 MCP `ask` tool may block
//! briefly on a fresh ask as a fast path, but a timeout returns "ask #N
//! still open" and the answer lands here to be collected later — an
//! in-flight RPC is state in the wrong place over hour-scale waits).
//!
//! DELIVERY vs WAKE. An answer is delivered when the asker collects it: its
//! blocking RPC returns, a Claude/Codex turn-boundary `inbox` injection, or an
//! explicit `get_ask` (`get_ask` and the RPC both stamp `delivered_at`). A
//! session PARKED IDLE at its prompt starts no turn, so nothing consumes the
//! answer until it is poked — `asks wake <id>` is that poke. It is a TRIGGER,
//! not a second delivery path: it types a fixed `[Deck] …call get_ask N` line
//! (via [`agents::send_text`], submitted) so the asker fetches the answer
//! itself — the one collection path every harness has (agy has no injection),
//! which stamps delivery on its own. So wake carries no answer content and
//! never touches `delivered_at`; it no-ops on a `blocking` ask (the RPC
//! delivers, and there is no prompt to type into) and defers to the send
//! status gate for a busy/socket-less session. The bar's answer button reads
//! the asker's live status to label itself "Trigger" (idle → will wake) vs
//! "Enqueue" (busy/blocking → the harness collects it later).
//!
//! State lives in `${XDG_RUNTIME_DIR:-/tmp}/battlestation-asks/` — its own
//! dir, a SIBLING of battlestation-ws (the session scan owns that dir's
//! non-dot namespace, and the stream engine's trigger filter serves whole
//! directories). Runtime lifetime on purpose: asks reference sessions and
//! neither survives a reboot. Two files: `asks.json`, one object
//! `{"next_id": <int>, "asks": [{id, session, kind, ws, type, title,
//! body, options, urgency, estimate_min, note, state, answer, created,
//! answered_at, delivered_at, waiting_pid, revisions?, revised_at?}]}`
//! written atomically (a
//! corrupt store reads as fresh — the ids it named are gone with it);
//! and `order`, the
//! HUMAN's queue order (ask ids, map-file format). Writers hold a
//! blocking exclusive flock on `<dir>/.lock` across read-modify-write;
//! readers ride the atomic renames lock-free (the map/prefs locking
//! rule).
//!
//! ONE OPEN CARD PER AGENT. A post from a session that already has an open
//! ask REVISES that ask in place ([`asks::create`]): type, title, body,
//! options, urgency and estimate are replaced, `revisions` counts up and
//! `revised_at` is stamped; the id — hence the human's queue position — and
//! the human's note and draft survive. The Deck then shows one current card
//! per agent rather than a pile of superseded ones, so the MCP tools tell
//! agents to make every post the complete current picture. An empty session
//! (identity unresolved) never merges; once the card is answered, the next
//! post is a new card.
//!
//! TWO OWNERSHIP NAMESPACES, never one field. Agents own `urgency`
//! (low|medium|high) and `estimate_min` (their estimate of HUMAN minutes
//! needed) — `asks update` may change exactly those, so escalation means
//! "my urgency rose", never "I moved myself up". The human owns the rest:
//! the reply text and the completion, DECOUPLED on purpose. `asks reply`
//! sets/updates the text without touching state (empty clears): on an
//! open ask it is a DRAFT, and because the block loop releases on STATE,
//! a draft never releases a blocked asker — the human keeps revising
//! while "still working on it", while an agent peeking via get_ask sees
//! the reply-in-progress. `asks complete` is the releasing transition
//! (legal with no text — an ack is an answer); `asks answer` composes
//! reply + complete in one locked write (open only — re-answering would
//! clobber what the asker may have collected); `asks reopen` walks
//! answered back to open KEEPING the text as a draft, with the honest
//! caveat that an asker who already collected the answer can't have it
//! recalled — reopen governs the queue, not the past. Also the human's:
//! `note` (the freeform quick-tag: "working on it"; visible to every
//! agent through the stream — the human half of the coordination
//! conversation), dismissal, and the ORDER: the queue is FIFO by
//! `created`, and only the human reorders (`asks order set`, the panel
//! drag). POSTING IS MANDATORY, NOT JUDGED: an agent needing
//! feedback MUST post — proceeding without feedback is the failure mode,
//! and queue depth is never a reason to self-censor. The norm is carried
//! by the stage-2 MCP tool descriptions (the one prompt surface every
//! session gets) plus each harness's stowed global instructions.
//!
//! DELIVERY IS TRACKED, NOT ASSUMED: `delivered_at` stamps only when the
//! answer actually reaches its asker — exactly three stamp points: the
//! blocking `ask` call returning the answer (the asker's own call by
//! construction), `get_ask` returning an ANSWERED ask to the session that
//! posted it, and `asks inbox` — turn-boundary delivery: a SYNCHRONOUS
//! UserPromptSubmit hook (hook contract: payload on stdin, optional
//! `--session-id` override, always exit 0, no session = print nothing)
//! that hands the session's answered, undelivered asks to the agent as
//! injected context the moment its next turn starts, collect-and-stamp
//! under one lock (the printed text IS the delivery; a failed stamp write
//! prints anyway — re-delivering beats losing an answer). A SECOND
//! synchronous UserPromptSubmit hook, `asks inject`, is the steering emit
//! (NOT delivery — it never stamps), gated on ONE master runtime flag, the
//! "Deck" checkbox (`asks deck on|off|toggle|status`; only explicit `off`
//! disables — absent/corrupt fails toward ON, the standing contract). Deck
//! ON injects human presence + open-ask count + the post-an-ask directive
//! under the same envelope; Deck OFF injects the owner-disabled notice
//! instead ("do not create new items; reading and collecting answers stays
//! fine") — a state statement either way, never silence, so agents always
//! know which regime they are in. `asks inject` is also context-aware: it
//! resolves this session's workspace and only softens to "answer inline"
//! when the human is active AND that workspace is on screen; otherwise it
//! says the terminal cannot reach them. The same Deck switch arms a THIRD
//! hook, `asks retrigger`, split across two events: `retrigger mark` stamps
//! turn-start at UserPromptSubmit, and bare `asks retrigger` is a Stop hook
//! that (Deck on, only when unwatched, once per stop via `stop_hook_active`)
//! re-prompts a turn ending in a question with no ask/notify posted — the
//! deterministic backstop behind the prose nudge. Deck OFF disarms it: the
//! switch that says "don't post" must not nag an agent into posting.
//! WIRING NOTE for this and every future prompt-time hook referencing bsctl:
//! the command
//! is called DIRECTLY, no shell armor — a synchronous UserPromptSubmit
//! hook that exits non-zero BLOCKS the human's prompt (seen live: a stale
//! binary without the verb turned a clap usage error into a blocked
//! prompt), and that loudness is DELIBERATE policy: a masked failure
//! (`|| true`) would hide real breakage forever, while a blocked prompt
//! gets fixed within the hour. The protection is deploy ordering — build
//! and install the binary BEFORE wiring config to a new verb; the verb
//! itself is contractually silent (exit 0) for every EXPECTED degraded
//! case (no session, empty store). Its output is
//! the hookSpecificOutput/additionalContext envelope: Claude Code
//! documents it for UserPromptSubmit and Codex's hook runtime models the
//! same wire shape (probed 0.142.5); agy has no injection surface — its
//! agents collect via get_ask (see setup/deps-00-antigravity.md). All
//! ownership checks share one predicate ([`asks::owns`]): both identities
//! non-empty AND equal — an unresolved identity never owns anything via
//! the empty==empty accident, and a foreign session peeking is not
//! delivery. CLI reads, the panel, `list_asks` and the world NEVER stamp
//! — a human looking is not delivery. Idempotent (first delivery wins);
//! `reopen` clears it (the next completion is undelivered by definition).
//! Tables render an answered+stamped row as `delivered`; the JSON `state`
//! stays "answered" with delivered_at as the discriminator (delivery is a
//! fact about an answered ask, not a third state). Dismissed-while-open
//! is deliberately NOT inboxed: the blocking path's dismissal text and
//! the `mine` rows cover it; a future need can add it here.
//!
//! BLOCKING IS LIVE STATE, sanitized at read time. `waiting_pid` (the MCP
//! server's own pid) is stamped when the `ask` block loop PARKS — never
//! for `wait_secs: 0`, which posts and returns — and cleared by the loop's
//! one shared exit (answered, dismissed, timeout, cancellation, EOF). A
//! server killed outright can't clear, so the field is internal-only:
//! every emitting surface goes through the published form, which computes
//! `blocking` = pid set AND that pid alive ([`sys::pid_alive`], the
//! session sweep's idiom) and strips the pid — a crashed server's stale marker reads as
//! not-blocking instead of lying forever. Queue tables carry a BLOCKING
//! column (yes/blank); the panel's row dot is this flag (green = an agent
//! is holding a turn open on this ask right now, grey = nobody waits
//! live) — urgency renders as colored text in the meta line, not the dot.
//!
//! Resolved queue order, emitted by every reader: open asks the order
//! file lists (in list order, tokens matching ids textually), then
//! remaining open asks FIFO by `created`, then answered-but-not-dismissed
//! asks newest-completion-first (`answered_at` descending — the done pile
//! reads like an archive; the order file deliberately does not apply to
//! them, they are past triage). Dismissed asks are excluded everywhere
//! except `asks get --id`, the direct record lookup (any state — the
//! debugging view). States: open -> answered (complete or answer) or ->
//! dismissed (from ANY state: dismissing an open ask is declining to
//! answer; idempotent, unknown ids are quiet); answered -> open again via
//! reopen.
//!
//! # MCP (`bsctl mcp --kind <k>`)
//!
//! A stdio MCP server giving every harness the asks queue, the human-wired
//! Switchboard and world queries — one server per session, spawned by the harness's MCP
//! config the way the hooks spawn `agents set`, with the same `--kind`
//! discriminator. Hand-rolled JSON-RPC 2.0 over stdio lines (no SDK: the
//! needed surface is five requests — initialize, ping, tools/list,
//! tools/call — plus tolerated lifecycle notifications and outbound
//! notifications/progress; an SDK would bring an async runtime to a
//! blocking line loop). The handshake echoes the client's protocol version
//! when known (2024-11-05 / 2025-03-26 / 2025-06-18 — wire-compatible for
//! this surface), else answers the newest known.
//!
//! SESSION IDENTITY: no harness tells an MCP server which session spawned
//! it, so the server resolves its own — the process ancestor walk names the
//! harness process (comm == kind, the hook rule) and the session file
//! recording that pid IS the session; its sid + ws ride every posted ask.
//! Unresolvable (headless, hooks not yet fired) degrades to posting with
//! empty session/null ws and retries per call — never fails. The identity
//! is also HANDED TO THE AGENT rather than left to archaeology: `whoami`
//! returns {session, kind, ws, win} (nulls while unresolved — it may
//! resolve on a later call), ask rows from list_asks/get_ask carry a
//! computed `mine` (the ownership rule: both sides non-empty and equal —
//! the delivered-stamp guard, one shared predicate), and when identity
//! has resolved by handshake time the initialize instructions name it
//! ("You are session `<sid>` on ws `<n>`."). `mine` is MCP-surface only: the
//! CLI, world and stream rows have no caller identity to compute it
//! against.
//!
//! TOOLS: `ask` (post a question, store-first, then block awaiting the
//! answer; answered -> the answer text, dismissed -> "proceed on judgment,
//! don't re-post" — dismissal is also the human's release valve for a
//! blocked agent — wait expiry -> "ask #N remains open" as a SUCCESS: the
//! RPC is only a fast path and the store outlives it; the answered
//! return is also delivery stamp point 1 — see the asks section),
//! `notify` (non-blocking review/FYI post), `list_asks` / `get_ask` (the
//! queue and the late-answer collection; an own-session get_ask of an
//! answered ask is delivery stamp point 2 — stamp point 3 is the `asks
//! inbox` turn-start hook, which usually beats the agent to it: answers
//! not waited for arrive as injected context on the next turn, and the
//! descriptions tell agents to get_ask before ever RE-RAISING an ask
//! with the human), `update_ask` (urgency/estimate only, own
//! asks only — the two-namespaces rule enforced at the tool boundary),
//! `world` (the status object; no general desktop mutation), `whoami` (the
//! server's resolved identity, above), and the four communication tools in the
//! Switchboard section. The tool DESCRIPTIONS
//! carry the mandatory-post norm — they are the one prompt surface every
//! session of every harness receives — as does the initialize
//! `instructions` field; their wording is contract, not copy.
//!
//! THE WAIT IS AGENT-OWNED: `ask` takes `wait_secs` — 0 = post and return
//! immediately (collect via get_ask), omitted = the server's --block-secs
//! default (90), explicit values clamped to 24h. Hour-scale waits are
//! legitimate (a truly blocked agent waiting IS using its time well), so
//! the block is PROTOCOL-RESPONSIVE: stdin is poll(2)-multiplexed with the
//! 500ms store poll — a `ping` is ponged mid-block, `notifications/
//! cancelled` for the in-flight call ends the block with NO response (per
//! spec) while the ask STAYS open (the store is truth; cancellation is
//! transport, not triage), any other request gets a -32000 busy error
//! naming the open ask (silence would deadlock the client), and stdin EOF
//! is shutdown (exit 0). Progress notifications flow ~10s when the client
//! sent a progressToken — on resettable client timeouts they are what
//! keeps a long wait alive. Waits beyond a client's own tool-timeout
//! ceiling die client-side; the ask survives that too.
//!
//! WIRING (per harness, verified live 2026-07-04): Claude Code reads user-
//! scope servers from `~/.claude.json` only (settings.json `mcpServers` is
//! ignored — probed empirically on 2.1.200), which is unstowable state, so
//! registration is a one-time `claude mcp add --scope user` documented in
//! setup/deps-00-claude-code.md. Codex: `[mcp_servers.battlestation]` in
//! the stowed config.toml (the filter keeps `mcp_servers` sections).
//! Antigravity: `~/.gemini/config/mcp_config.json` (its embedded docs name
//! it; standard mcpServers shape), stowed alongside hooks.json. Codex and
//! agy exec the command directly (no shell), so both wire through
//! `/bin/sh -c 'exec "$HOME/..."'` for expansion; Claude stores the
//! absolute path at add time. CLIENT TOOL-TIMEOUT CEILINGS, raised to 2h
//! for the long waits: Claude Code via MCP_TOOL_TIMEOUT=7200000 (ms; env
//! var name verified in the 2.1.201 binary) in the stowed settings.json
//! `env` block (the claude-settings filter whitelists `env`); Codex via
//! `tool_timeout_sec = 7200` (key verified in the 0.142.5 binary) on the
//! server entry. Antigravity exposes no attributable MCP timeout knob
//! (probed 1.0.16) — its ceiling is whatever the binary defaults to, and
//! long agy waits may die client-side (the ask survives).
//!
//! # Presence (`bsctl presence`)
//!
//! Is the human at the desk? hypridle is the machine's idle authority: the
//! stowed listener (hypridle.conf, timeout 120s) runs `presence set idle`
//! when the desk goes quiet and `presence set active` on resume — the
//! human never runs `set` by hand in normal operation; bsctl only records
//! the report. The file is `${XDG_RUNTIME_DIR:-/tmp}/battlestation-asks/
//! presence.json` — the ASKS dir on purpose: presence is
//! attention-adjacent state, the stream engine already watches that dir
//! (the non-dot name rides the existing trigger filter, so a presence flip
//! wakes every subscriber), and nothing there reads by pattern. One object
//! `{"state": "active"|"idle", "since": <float secs>}`, atomic write;
//! setting the SAME state twice never bumps `since` — hypridle's
//! on-timeout can re-fire without a resume between, and the idle duration
//! must accumulate across fires, not reset. Runtime lifetime: presence
//! dies with the boot, like the sessions it contextualizes.
//!
//! Before hypridle's first transition after a boot or restart the file is
//! absent and presence reads `unknown` — hypridle has no startup hook to
//! prime it, and an honest unknown beats a guessed active. Readers:
//! `presence get` (text `active` / `idle 43m` / `unknown`; json adds
//! `since` + `idle_secs`), the world's `human` section, and the MCP `ask`
//! timeout text, which tells a waiting agent how long the human has been
//! idle (a minute or more) so it can weigh continuing other work against
//! a longer wait. Recovery boundary: hypridle's lock/sleep duties never
//! depend on bsctl — a missing/broken binary just fails the report
//! commands harmlessly.
//!
//! # The battlespace map (`bsctl ws map`)
//!
//! Navigate/move by BATTLESPACE instead of Hyprland's immutable workspace
//! id. Hyprland has no way to renumber a workspace, so "reordering" is
//! purely a display-layer remap: ws-ids stay put, and a persisted list
//! maps bs-id <-> ws-id. The battlestation-workspaces bar plugin renders
//! battlespace order (pills are labelled by bs-id) and drives
//! `bsctl ws map set` when a pill is dragged — bsctl is the file's only
//! author, and the widget learns the result back through its status
//! stream, never from the file.
//!
//! The map file, `${XDG_STATE_HOME:-$HOME/.local/state}/
//! battlestation-workspaces/map`, is ws-ids in battlespace order,
//! space-separated with a trailing newline: `3 1 2 5 4\n`. Resolved order =
//! the listed ids that currently exist (in list order), followed by any
//! live workspaces not listed — numbered ids ascending, then NAMED
//! workspaces (negative ids, e.g. the `gaming` window-rule target) in
//! creation order, so a game opening never steals bs-id 1 from the number
//! row; missing/empty file => identity. Dispatch caveat: the target-taking
//! dispatchers (`focus`, `window.move`) parse a negative NUMBER as a
//! relative jump, so named workspaces are dispatched as `"name:<name>"`
//! (`ws::WsToken`; probed live).
//! Tokens match live ids TEXTUALLY ("07" never matches id 7, and a
//! repeated token repeats in the output). "Live" excludes workspaces whose
//! name starts with `special:` — matching what the bar shows.
//!
//! `map get` prints the resolved join (bs-id, ws-id, name, display,
//! windows, active) — THE learning view of the model. `map set <ws-id>..`
//! replaces the file with the FULL list; the payload is ws-ids, never
//! positions — a permutation of positions would be relative to the map it
//! replaces and compose confusingly across rapid writes, while ws-ids
//! denote stably (and are exactly what a pill drag produces). `map reset`
//! truncates IN PLACE, falling back to identity order.
//!
//! # Workspace->display preference (`bsctl ws prefs`)
//!
//! Hyprland evacuates a disappearing display's workspaces to the survivors
//! and never moves them back on replug — so a workspace CAN prefer an
//! output, and an arriving output collects its workspaces. The prefs file
//! (`prefs`, the map file's sibling, same persistence rationale: a
//! preference is user INTENT and intent outlives boots — workspace ids are
//! stable habits under global numbering) is plain text, one `<ws-id>
//! <output>` pair per line, sorted by id, trailing newline. Missing/empty
//! file = no preferences; unparseable lines are skipped (one corrupt line
//! loses one preference, never the file); a duplicated id keeps the last
//! line (later = newer intent).
//!
//! SPARSE BY DESIGN: most workspaces have no preference and are entirely
//! Hyprland's business — a new workspace is born unmanaged and stays so
//! until explicitly homed. The ONLY writers are the two homing verbs:
//! `prefs add (--bs-id|--ws-id) (--display-id|--display-name)` — explicit;
//! `--display-name` is accepted VERBATIM even when absent (pre-declaring a
//! home for the dock display is the feature's main move) while
//! `--display-id` must resolve (an id only numbers what's plugged in) —
//! and `ws send workspace`, because an explicit move IS the user homing
//! that workspace (unconditional overwrite). Reorders, drags and every
//! bulk operation never stamp; the stream engine and Hyprland never stamp
//! (evacuations and automatic restores are not intent — that asymmetry IS
//! the model). Unplug is a non-event: nothing is recorded at teardown
//! time, so there is no race against Hyprland's own evacuation. `prefs rm
//! (--bs-id|--ws-id|--all)` deletes (idempotent; `--all` writes the empty
//! file rather than deleting it).
//!
//! APPLYING: `prefs get` lists the preferences with reality annotations
//! (output present, workspace live). `prefs reconcile` moves every live
//! workspace that prefers a PRESENT output and sits elsewhere, via the
//! bounded settle machinery (`ws::restore_strays`: re-read placement every
//! 200ms, up to 5 passes, stop after a clean one) — a display gaining
//! workspaces then SHOWS one of its preferred ones (never a dead id;
//! focusing a dead id would CREATE it), other displays keep their view,
//! and the keyboard ends on the focused display. The stream engine runs
//! the same apply scoped to the arriving output on `monitoraddedv2` — its
//! only dispatch power (see "Streaming").
//!
//! ## Locking
//!
//! Every read-modify-write of the map/prefs files (map set/reset, prefs
//! add/rm, the send-workspace stamp) holds a blocking exclusive flock on
//! `<dir>/.lock` across load->modify->save, so concurrent writers can't
//! lose each other's update. READERS take no lock: every write lands by
//! atomic rename (or a single write(2) for the map), so a reader sees old
//! or new bytes, never a torn file. Best-effort: if the lock file can't be
//! created the write proceeds unlocked — state must never be droppable
//! because /run filled up.
//!
//! # The world (`bsctl status`)
//!
//! The full state in one object — text is the at-a-glance human overview
//! (the asks queue FIRST — who needs you outranks what the desk looks
//! like — then displays, their battlespaces, agents, prefs waiting for
//! absent displays), json is the machine feed and, with `--stream`, THE
//! subscription the widget lives on. Schema (one compact line):
//!
//! `{"asks": [ ...exactly `asks get`'s resolved rows... ],
//!   "displays": [{id, name, x, y, focused, activeWs, specialShowing}],
//!   "workspaces": [{ws, bs, name, display, windows, active, pref}],
//!   "prefs": [{ws, display, present, live}],
//!   "agents": [ ...exactly `agents get`'s rows... ],
//!   "comms": {agents: [...], links: [...]},
//!   "usage": { ...exactly `agents usage`'s object... },
//!   "human": {state, idle_secs}}`
//!
//! `workspaces` is the battlespace join in battlespace order; `name` is
//! null while a workspace is unnamed (Hyprland names every workspace its
//! own number until someone renames it); `pref` is null for the unhomed
//! majority; `active` = some display is showing it. If EITHER compositor
//! query fails, `displays` and `workspaces` are `null` — not `[]`, which
//! would read as a true empty world — so a consumer keeps its last state
//! across a compositor restart. `prefs` is file truth and always present,
//! but its annotations degrade to null without a compositor to ask;
//! `asks` is file truth ([] when the queue is empty, never null),
//! `agents` and `comms` are file+proc truth, and `human` is file truth (state
//! "unknown" before hypridle's first report; `idle_secs` is 0 while
//! active — the direct answer, never null-as-no-data — the accumulated
//! duration while idle, and null only while unknown) — none of the
//! three ever null.
//!
//! # Streaming (`--stream`)
//!
//! Any subscriber-shaped query — `status`, `agents get`, `asks get`,
//! `ws map get`, `ws prefs get`, `display get` — takes `--stream`: emit
//! the full result
//! now, then re-emit it whenever it changes. `--stream` is orthogonal to
//! `--format`; the FRAMING follows the format. json: NDJSON, one compact
//! line per emission — the machine dialect. text: the same renders framed
//! for eyes — on a tty, clear screen + cursor home before each emission
//! (watch(1)-style; `bsctl status --stream` is a live dashboard), piped,
//! emissions separated by one blank line (the first unseparated). The tty
//! check is isatty(1), once at startup. An empty text result stays empty
//! (no lonely headers): a tty clears to blank — the world really emptied —
//! and a pipe sees a lone separator. Nothing watches bsctl's files
//! but bsctl: subscribers spawn the process and read stdout. Each
//! subscriber owns its own process — there is no shared output file, which
//! is why the old single-writer flock election and its hot-standby
//! machinery no longer exist.
//!
//! The engine folds three wake sources into one re-evaluation: ONE dir
//! watcher fd ([`watch`]: inotify on Linux, kqueue on macOS) on the runtime
//! agent-state dir, the persistent map/prefs dir, the asks dir and the
//! comms dir (each dir's protocol files are exactly its non-dot entries;
//! kqueue cannot name entries, so on macOS any entry change triggers and
//! the dedupe absorbs it), Hyprland's `.socket2.sock` event stream, and a
//! 10s tick (session pids dying and markers aging are invisible to the
//! watcher). The FIRST emission happens only after the dirs exist and the
//! watcher is armed, so a subscriber may act on its first line without
//! racing the engine. Bursts
//! coalesce ~50ms (bounded rounds so a steady stream can't starve
//! emission); emissions dedupe on the serialized result, so a subscriber
//! is never woken for nothing. The socket2 events that warrant
//! re-evaluation: workspace(v2), createworkspace(v2), destroyworkspace(v2),
//! moveworkspace(v2), renameworkspace, focusedmon(v2), monitoradded(v2),
//! monitorremoved(v2), openwindow, closewindow, movewindow(v2),
//! activespecial(v2), configreloaded; everything else — notably the noisy
//! windowtitle*/activewindow*, which nothing rendered depends on — is
//! ignored. Error surface: the FIRST evaluation's failure aborts with its
//! exit code (a bad selector must fail loudly at spawn time, not stream
//! nothing); later failures skip the emission (mid-flux state resolves by
//! the next event). A closed stdout is the one CLEAN exit (0): the
//! subscriber left, streaming to nobody is done, not broken. A socket2
//! disconnect (compositor restart) rides the transient error path: log to
//! stderr once, sleep 1s, re-init and reconnect; if socket2 can't connect
//! at all (no Hyprland), the stream runs DEGRADED — file events keep
//! flowing, compositor-derived sections ride the null path.
//!
//! ONE deliberate exception to the engine's read-only role: on
//! `monitoraddedv2` the arriving output's preferences are applied (the
//! prefs contract above). Several subscribers may be streaming at once and
//! a double apply would double the dispatch and the focus churn, so a
//! single APPLIER is elected: first process to see an arrival wins a
//! NONBLOCKING flock on `<state-dir>/.apply.lock` and keeps it for its
//! lifetime; losers skip, knowing a winner exists; when the winner dies
//! the kernel drops its lock and the next arrival elects a survivor. The
//! apply runs AFTER emitting, so subscribers see the world before the
//! moves land, then again as they do.
//!
//! # Movement (`bsctl ws focus` / `bsctl ws send`)
//!
//! One selector grammar, mutation split: `focus` never mutates, `send`
//! always does, `--focus` on send follows the moved thing. `focus
//! (--bs-id|--bs-rel|--ws-id|--display-id|--display-name|--session)`
//! focuses the workspace (wherever it lives), the display (its active
//! workspace), or an agent session's terminal WINDOW — `--session` (focus
//! only; selectors earn their spots) resolves the session record and
//! dispatches its `win` address, falling back to its `ws` when the record
//! predates the address capture; an unknown session errors loudly (a
//! caller bug, not a keybind grazing the edge).
//! `send window <same selectors> [--focus]` moves the active window — a
//! display target means that display's ACTIVE workspace. `send workspace
//! (--display-id|--display-name) [--focus]` moves the active workspace to
//! a display, keeping its ws-id (workspace ids are untouched by monitor
//! moves, so the map never needs migration), stamps the preference (see
//! prefs), and pins focus explicitly rather than trusting the move's
//! version-dependent inherent focus — `--focus` lands on the moved
//! workspace, stay re-focuses the source display. Sending to the display
//! it's already on is a no-op.
//!
//! Selector edges: a bs-id off the map's end is a SILENT exit 1 — keybinds
//! hit it constantly (SUPER+8 with five workspaces) and their stderr goes
//! nowhere useful; `--bs-rel` steps from the active workspace's position,
//! clamped to the ends (an active outside the order, e.g. special,
//! defaults to position 1; an empty world is a no-op exit 0); focusing a
//! nonexistent `--ws-id` CREATES that workspace (Hyprland semantics,
//! documented in the help); unknown display ids/names error loudly listing
//! the valid numbering.
//!
//! Dispatch goes through the Lua API (`hl.dsp.*` strings) because the Lua
//! config parser rejects the legacy `hyprctl dispatch` forms; the exact
//! strings are the live-verified known-good ones (Hyprland 0.55.4:
//! `hl.dsp.focus({ workspace/monitor })`, `hl.dsp.window.move({ workspace,
//! follow })`, `hl.dsp.workspace.move({ workspace, monitor })`,
//! `hl.dsp.workspace.rename({ workspace, name })`), unchanged by the CLI
//! restructure and pinned byte-for-byte in tests.
//!
//! `ws name get/set/rm` reads and writes workspace display names (rename
//! never renumbers; an empty name resets to the id's number — one Hyprland
//! call covers both set and reset). `name rm` accepts the row filters
//! (`--all`, one workspace, one display's workspaces) and resets every
//! match.
//!
//! # Display management (`bsctl display`)
//!
//! The human/diagnostic tool for display state; the AUTOMATED recovery
//! paths stay shell per AGENTS.md (hypridle's after_sleep_cmd ->
//! displays-on.sh, the lid binds -> clamshell.sh,
//! restart_crashed_lock.sh forever).
//!
//! Core semantic constraint (AGENTS.md gotcha): the dpms dispatcher is
//! TOGGLE-ONLY. The string form `hl.dsp.dpms("on")` toggles EVERY monitor;
//! the table form `hl.dsp.dpms({ monitor = "X" })` toggles exactly one;
//! neither can "set". So every dpms mutation here is read-before-toggle:
//! read `dpmsStatus` from `j/monitors all`, emit the TABLE-FORM toggle
//! only when the state differs. Corollaries: `set dpms` is idempotent by
//! construction, and disabled outputs are refused (their dpmsStatus is
//! meaningless — a lid-disabled panel reports dpms on — and runtime
//! dpms/eval calls no-op on disabled outputs; `reset`/reload re-enables).
//!
//! - `get [--display-id|--display-name] [--format]` — per-output table
//!   (from `j/monitors all`, with the display-id column; disabled outputs
//!   show `-`) + lid state (`/proc/acpi/button/lid/*/state`; no lid device
//!   -> desktop, line omitted) + WARNING lines with remedies. A selector
//!   narrows the table; the lid line and warnings stay — they are the
//!   report's value and cost nothing. Warnings never affect the exit code.
//! - `set dpms (--display-id|--display-name) (--on|--off)` — safe dpms
//!   targeting as above; names resolve against ALL outputs so the
//!   disabled-panel refusal still fires; unknown targets error listing the
//!   valid ones.
//! - `reset` — displays-on.sh's reset flow, argument-free on purpose
//!   (recovery must be dumb): `reload` (re-applies monitors.lua), shell
//!   out to clamshell.sh auto (it OWNS the lid policy), then dpms-on all
//!   enabled outputs with bounded re-read retries.
//!
//! # Display scale (`bsctl display set scale`)
//!
//! Step a monitor's scale along a fixed ladder at runtime, preserving its
//! mode. The selector is optional and defaults to the FOCUSED monitor
//! (what the zoom keybinds mean). The ladder is `1.0 1.25 1.5 1.75 2.0
//! 2.5 3.0` (rung 0 = native). Hyprland snaps fractional scales to its own
//! 1/120 grid and the achievable values are irregular per panel, so the
//! REPORTED scale can't drive deterministic stepping — the rung INDEX is
//! persisted per monitor instead, at
//! `${XDG_RUNTIME_DIR:-/tmp}/hypr-display-scale.<name>` (the index in
//! decimal + newline; runtime-dir state, gone on reboot — like scale
//! itself, which reverts to monitors.lua on reload).
//!
//! `--up`/`--down` start from the saved index when present, else the rung
//! nearest the reported scale (ties toward the lower rung); step ±1; clamp
//! to the ladder; persist the NEW index; then eval `hl.monitor({ output,
//! mode, position, scale })` — mode AND position preserved from the
//! monitor's current state (re-declaring with position "auto" would let
//! Hyprland RE-PLACE the output and migrate its workspaces). `--value <v>`
//! evals the given scale (positive finite; Hyprland snaps it to the 1/120
//! grid, so the applied value may differ slightly) and persists the
//! NEAREST rung so later steps stay deterministic from wherever it landed.
//! `--reset` deletes the state file and evals `scale = "auto"` — the
//! quoted Lua STRING, vs a bare Lua number for explicit scales; the
//! quoting is semantic. State is written before the dispatch, so the exit
//! code is the eval's and a rejected eval still leaves the index
//! persisted. After any scale eval: right-hand neighbors are re-flowed to
//! absolute targets (Hyprland re-flows auto-positioned monitors on SOME
//! runtime changes but not others — never apply relative deltas to
//! observed state) and strayed workspaces are settled home
//! (`ws::restore_strays`).
//!
//! # Plan usage (`bsctl agents usage`)
//!
//! Plan usage per harness kind: `{"<kind>": {"sessionPct": <int>,
//! "sessionResets": "...", "weeklyPct": <int>, "weeklyResets": "...",
//! "asOf"?: "...", "scoped"?: [{label, pct, resets}], "monthlyPct"?: <int>,
//! "monthlySpent"?, "monthlyLimit"?, "monthlyCurrency"?}}` — the optional
//! keys appear only when the account has them (claude: per-model weekly
//! limits, and the pay-as-you-go monthly cap while it is enabled) — kinds with nothing known are simply absent, so `{}`
//! means "nothing known", never an error (text renders the house table, or
//! nothing at all when empty). Providers: claude (the OAuth usage endpoint
//! — the same data as `/usage`) and codex (the latest `rate_limits` record
//! in Codex's own session logs under `$CODEX_HOME/sessions`: no network,
//! as fresh as the last Codex turn, which `asOf` states; windows map by
//! length, a window the plan lacks is omitted — some plans have only the
//! weekly one — and a window whose reset time has passed reads 0%). Adding one
//! is a single entry in usage.rs's provider table. `--kind` filters to one
//! kind.
//!
//! The claude reading is cached at `${XDG_CACHE_HOME:-$HOME/.cache}/
//! claude-usage.json` (ttl 240s; the cache stores the bare reading — kind
//! indexing is output shape). Refreshes are serialized with flock(2) on
//! `<cache>.lock`, so every poller and streamer combined pays at most one
//! fetch per TTL — losers block, then serve whatever the winner cached.
//! Every failed refresh (non-200, malformed body, missing token) serves
//! the STALE cache instead of nothing — stale beats absent, and the
//! untouched mtime means the next call retries — so a rate-limited (429)
//! or expired-token (401) request never clobbers or blanks a good value.
//! The fetch is bounded (`curl --max-time 6`): it sits on the stream
//! engine's tick path and must never hang a subscriber unbounded. The
//! OAuth token comes from `~/.claude/.credentials.json`, else (macOS,
//! where Claude Code writes no such file) the login Keychain item
//! `Claude Code-credentials` via `security find-generic-password -w` —
//! the same JSON either way (`.claudeAiOauth.accessToken`;
//! missing/unreadable -> nothing known). It is passed to curl on stdin,
//! never in argv.
//!
//! # Window managers (`ipc.rs`, `yabai.rs`, `aerospace.rs`)
//!
//! bsctl drives one window manager per process, picked by [`ipc::wm`]:
//! `BSCTL_WM=hyprland|yabai|aerospace` when set, else by OS (yabai on
//! macOS, Hyprland elsewhere). Everything downstream of `ipc` consumes
//! Hyprland-shaped JSON and mutates through [`ws::Action`] + [`ipc::act`],
//! so the battlespace model, the world and every `ws` verb are
//! backend-neutral. Raw Lua (`ipc::dispatch`/`eval`/`reload`) and the whole
//! `display` domain are Hyprland-only and refuse elsewhere.
//!
//! Shared by the macOS backends: workspace display names live in bsctl's
//! `names` file (`<id> <name>` lines, a sibling of `map`/`prefs`, written
//! by `ws name set|rm`), since neither window manager has a rename. A
//! session's window is the first window whose app pid is an ancestor of
//! the hook — narrowed, when several match (kitty serves every window from
//! one process on macOS), to the OS window kitty reports for the hook's
//! `KITTY_WINDOW_ID` (`aerospace::pick_client`).
//!
//! yabai mapping ([`yabai`], the macOS default): workspaces are native
//! Mission Control desktops, so macOS owns window placement and every other
//! app behaves as it always does; yabai tiles what its rules manage
//! (kitty), answers queries and moves windows. A ws-id is the desktop's
//! Mission Control number — user desktops (native fullscreen spaces
//! excluded) in yabai's global space order, 1-based, the number macOS's
//! "Switch to Desktop N" shortcut uses. It shifts when desktops are added,
//! removed or reordered, and names and the battlespace map follow the
//! number. Displays are named "Built-in Display" / "External Display" (from
//! CoreGraphics; yabai reports no names) with real frame geometry. With SIP
//! enabled (verified macOS 27.2, yabai HEAD 477e859): `ws focus` posts the
//! system's Ctrl+<N> desktop shortcut (it must be enabled, and the app
//! running bsctl needs Accessibility permission; without it a desktop
//! holding a window is reached by focusing that window, and
//! `BSCTL_NO_KEYSTROKES=1` forces that path — the tests set it), because
//! yabai's own switching is ignored by macOS 27; desktops past 9 have no
//! shortcut and are reached through a window. `ws send workspace` refuses:
//! moving a desktop between displays needs yabai's scripting addition (SIP
//! off), and Mission Control does it natively by drag. yabai has no event
//! stream: its signals run `ws changed`, which atomically rewrites the
//! `wm-changed` file beside `map` (content never read) so the stream's dir
//! watcher wakes; every yabai mutation does the same.
//!
//! AeroSpace mapping ([`aerospace`], `BSCTL_WM=aerospace`): emulated
//! workspaces, kept for setups that prefer them. A ws-id is an AeroSpace
//! workspace whose NAME is a positive integer (declare them persistent);
//! other workspaces are invisible to bsctl. Displays are numbered by
//! AeroSpace's left-to-right `monitor-id`; the world's `displays[].x` is
//! that ordinal, not pixels. Stream events come from a supervised
//! `aerospace subscribe` child; when it exits (AeroSpace not running) the
//! stream runs on files alone and retries every slow tick.
//!
//! # Hyprland IPC (`ipc.rs`)
//!
//! Every compositor-facing call goes through [`ipc`]: a direct client of
//! the request socket
//! `$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock`, one
//! request per connection (write command, shutdown write, read reply to
//! EOF). Instance discovery: the env var first (empty counts as unset),
//! else the newest-mtime dir under `$XDG_RUNTIME_DIR/hypr/` — the
//! restart_crashed_lock.sh walk, so VT/recovery contexts still resolve.
//!
//! Wire format, verified live against Hyprland 0.55.4 (2026-07-03):
//! `j/<query>` returns JSON (`j/monitors all`, `j/workspaces`,
//! `j/activeworkspace`, `j/clients` verified); a leading `/` is rejected
//! ("unknown request") and `[[BATCH]]` is accepted but unnecessary for
//! single requests. `dispatch <cmd>` / `reload` / `eval <lua>` reply with
//! the literal `ok` on success, an error string on rejection (verified
//! with a no-op `hl.dsp.focus` refocus of the active workspace; for eval,
//! with a read-only `return 1+1` and an `hl.monitor` re-assert of a
//! disabled output, which no-ops per the AGENTS.md gotcha). hyprctl prints
//! those error strings to STDOUT and still exits 0 — a rejected dispatch
//! has never been a non-zero exit — and bsctl keeps that exit-code
//! contract.
//!
//! Fallback policy: on ANY socket failure (connect, io, unparseable JSON,
//! non-ok dispatch reply) the same request is retried by spawning hyprctl,
//! which always speaks the running compositor's protocol on this rolling
//! release — the safety net for wire-format drift. A non-ok reply means
//! the request was rejected, not half-executed, so the retry cannot
//! double-fire.
//!
//! The EVENT socket, `.socket2.sock` (same instance dir), is exposed via
//! `ipc::event_socket_path()`: connect, send nothing, read
//! newline-delimited `EVENT>>DATA` lines forever (verified live, Hyprland
//! 0.55.4). It has no hyprctl fallback — it is a stream, not a request —
//! so its consumer (the `--stream` engine) treats connect failure as
//! degraded mode.

pub mod aerospace;
pub mod agents;
pub mod asks;
pub mod comms;
pub mod display;
pub mod ipc;
pub mod mcp;
pub mod presence;
pub mod proto;
pub mod scale;
pub mod sessions;
pub mod stream;
pub mod sys;
pub mod usage;
pub mod watch;
pub mod world;
pub mod ws;
pub mod yabai;
