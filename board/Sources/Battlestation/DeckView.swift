import SwiftUI

/// The Deck as an inbox: a dense queue on the left (one row per ask, the
/// human's order — the stream already resolves it), the selected ask always
/// fully open on the right. No expand/collapse step. Every control is the
/// bsctl verb the Linux panel runs (Panel.qml, asks mode). Keyboard, all on
/// ⌘ so typing a reply can never fire one: ⌘J/⌘K move, ⌘1-9 pick an option,
/// ⌘R reply, ⌘↵ send, ⌘E dismiss, ⌘G jump.
struct DeckView: View {
    @Environment(Store.self) private var store
    @Environment(\.isSnapshot) private var isSnapshot
    @State private var filter: String?
    @AppStorage("hideDelivered") private var hideDelivered = true

    private var world: World { store.world }

    /// Rows shown, in sections: questions/reviews first, FYIs, then answered.
    private var sections: [(String, [Ask])] {
        let mine = world.allAsks.filter { k in
            (filter == nil || k.session == filter)
                && !(hideDelivered && !k.isOpen && k.delivered_at != nil)
        }
        return [
            ("Needs you", mine.filter { $0.isOpen && $0.type != "notify" }),
            ("FYI", mine.filter { $0.isOpen && $0.type == "notify" }),
            ("Answered", mine.filter { !$0.isOpen }),
        ].filter { !$0.1.isEmpty }
    }

    private var flat: [Ask] { sections.flatMap(\.1) }

    /// The selection: the store's (a notification click sets it), else the
    /// first row — so something is always open to read.
    private var selected: Ask? {
        flat.first { $0.id == store.expandedAsk } ?? flat.first
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            header
            AgentStrip(filter: $filter)
            if flat.isEmpty {
                ContentUnavailableView("Nothing on the Deck", systemImage: "tray",
                                       description: Text("Agents post here when they need you."))
            } else {
                HStack(alignment: .top, spacing: 0) {
                    queue.frame(width: 360)
                    Rectangle().fill(Theme.line).frame(width: 1)
                    if let k = selected {
                        ReadingPane(ask: k, order: world.openAsks.map(\.id), onMove: move)
                            .id(k.id)
                            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                    }
                }
                .background(RoundedRectangle(cornerRadius: 9).fill(Theme.surface))
                .overlay(RoundedRectangle(cornerRadius: 9).stroke(Theme.line))
                .clipShape(RoundedRectangle(cornerRadius: 9))
            }
        }
        .background {
            // Queue navigation as key equivalents (hidden buttons).
            Button("") { step(1) }.keyboardShortcut("j", modifiers: .command).hidden()
            Button("") { step(-1) }.keyboardShortcut("k", modifiers: .command).hidden()
        }
    }

    private var header: some View {
        let open = world.openAsks
        return HStack(spacing: 12) {
            Text("\(open.count) open").font(.headline)
            let blocking = open.filter(\.isBlocking).count
            if blocking > 0 {
                Text("\(blocking) blocking").font(.subheadline).foregroundStyle(Theme.thinking)
            }
            Text("⌘J/⌘K move · ⌘1–9 answer · ⌘R reply · ⌘↵ send · ⌘E dismiss · ⌘G jump")
                .font(.caption).foregroundStyle(Theme.muted)
            Spacer()
            Toggle("Deck", isOn: Binding(get: { store.deckOn }, set: { store.setDeck($0) }))
                .toggleStyle(BSCheckbox())
                .help("On: agents are steered to post here. Off: they ask inline in their terminal.")
            Toggle("Hide delivered", isOn: $hideDelivered).toggleStyle(BSCheckbox())
        }
    }

    @ViewBuilder private var queue: some View {
        let rows = VStack(alignment: .leading, spacing: 0) {
            ForEach(sections, id: \.0) { title, items in
                Text("\(title) · \(items.count)")
                    .font(Theme.mono).foregroundStyle(Theme.muted)
                    .padding(.horizontal, 12).padding(.vertical, 5)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Theme.bg.opacity(0.5))
                ForEach(items) { k in
                    QueueRow(ask: k, selected: k.id == selected?.id)
                        .onTapGesture { store.expandedAsk = k.id }
                }
            }
        }
        if isSnapshot { rows } else { ScrollView { rows } }
    }

    private func step(_ d: Int) {
        let ids = flat.map(\.id)
        guard let cur = selected?.id, let i = ids.firstIndex(of: cur) else { return }
        store.expandedAsk = ids[min(max(i + d, 0), ids.count - 1)]
    }

    /// Reorder within the open asks and persist the full order (`asks order
    /// set` — the human owns the order; agents never reorder).
    private func move(_ id: Int, by delta: Int) {
        var ids = world.openAsks.map(\.id)
        guard let i = ids.firstIndex(of: id) else { return }
        let j = min(max(i + delta, 0), ids.count - 1)
        ids.swapAt(i, j)
        store.run(["asks", "order", "set"] + ids.map(String.init))
    }
}

/// Every agent, grouped by battlespace, with its open-ask count; click one
/// to show only its asks (click again for all).
private struct AgentStrip: View {
    @Environment(Store.self) private var store
    @Environment(\.isSnapshot) private var isSnapshot
    @Binding var filter: String?

    var body: some View {
        if isSnapshot { strip } else { ScrollView(.horizontal, showsIndicators: false) { strip } }
    }

    private var strip: some View {
        let w = store.world
        // Battlespaces in bs order, then the windowless background sessions.
        let groups: [(String, [Agent])] = w.lanes.compactMap { l in
            let ags = w.allAgents.filter { $0.ws == l.ws }
            return ags.isEmpty ? nil : ("\(l.bs) · \(w.label(ws: l.ws))", ags)
        } + [("background", w.allAgents.filter { $0.ws == nil })].filter { !$0.1.isEmpty }
        return HStack(spacing: 12) {
                ForEach(groups, id: \.0) { title, ags in
                    HStack(spacing: 4) {
                        Text(title).font(.caption.weight(.semibold))
                        ForEach(ags) { a in
                            let n = w.openAsks.filter { $0.session == a.session }.count
                            Button { filter = filter == a.session ? nil : a.session } label: {
                                HStack(spacing: 4) {
                                    BotIcon(kind: a.harness, status: a.state, size: 12)
                                    Text(a.name ?? a.harness).font(Theme.mono)
                                    if n > 0 {
                                        Text("\(n)").font(.system(size: 10, weight: .bold))
                                            .foregroundStyle(Theme.bg)
                                            .padding(.horizontal, 5)
                                            .background(Capsule().fill(Theme.waiting))
                                    }
                                }
                                .padding(.horizontal, 6).padding(.vertical, 2)
                                .background(RoundedRectangle(cornerRadius: 5)
                                    .fill(filter == a.session ? Theme.card : .clear))
                                .overlay(RoundedRectangle(cornerRadius: 5)
                                    .stroke(filter == a.session ? Theme.primary : .clear))
                            }
                            .buttonStyle(.plain)
                            .help(filter == a.session ? "Show every agent's asks" : "Show only \(a.name ?? "this agent")'s asks")
                        }
                    }
                    .padding(.trailing, 12)
                    .overlay(alignment: .trailing) { Rectangle().fill(Theme.line).frame(width: 1) }
                }
        }
    }
}

/// One line per ask: urgency bar, type glyph, title; agent · lane · note
/// underneath; age and blocking / option count at the right.
private struct QueueRow: View {
    @Environment(Store.self) private var store
    var ask: Ask
    var selected: Bool

    var body: some View {
        let asker = store.world.agent(session: ask.session)
        HStack(alignment: .center, spacing: 8) {
            Rectangle().fill(Theme.urgency(ask.urgency)).frame(width: 3)
            Text(askGlyph(ask.type)).font(.system(.caption, design: .monospaced).weight(.semibold))
                .foregroundStyle(Theme.muted).frame(width: 12)
            VStack(alignment: .leading, spacing: 2) {
                Text(ask.title ?? "(untitled)").font(.callout).lineLimit(1)
                Text([asker?.name ?? ask.kind ?? "agent", store.world.label(ws: ask.ws),
                      ask.revisionCount > 0 ? "revised" : nil,
                      ask.note.flatMap { $0.isEmpty ? nil : "note: \($0)" }]
                        .compactMap { $0 }.joined(separator: " · "))
                    .font(Theme.mono).foregroundStyle(Theme.muted).lineLimit(1)
            }
            Spacer(minLength: 6)
            VStack(alignment: .trailing, spacing: 2) {
                if let c = ask.created { Text(fmtAge(Date().timeIntervalSince1970 - c)).font(Theme.mono).foregroundStyle(Theme.muted) }
                if ask.isBlocking {
                    Text("▹ blocking").font(.system(size: 10, weight: .semibold, design: .monospaced)).foregroundStyle(Theme.thinking)
                } else if let n = ask.options?.count, n > 0, ask.isOpen {
                    Text("\(n) opts").font(Theme.mono).foregroundStyle(Theme.muted)
                } else if !ask.isOpen {
                    Text(ask.delivered_at != nil ? "delivered" : "awaiting pickup").font(Theme.mono).foregroundStyle(Theme.muted)
                }
            }
            .padding(.trailing, 10)
        }
        .frame(height: 44)
        .background(selected ? Theme.card : .clear)
        .overlay(alignment: .bottom) { Rectangle().fill(Theme.line).frame(height: 1) }
        .opacity(ask.isOpen ? 1 : 0.55)
        .contentShape(Rectangle())
    }
}

/// The selected ask, always fully open: who, the Markdown body, options
/// (numbered for the keyboard), the reply box and the actions.
private struct ReadingPane: View {
    @Environment(Store.self) private var store
    @Environment(\.isSnapshot) private var isSnapshot
    var ask: Ask
    var order: [Int]
    var onMove: (Int, Int) -> Void
    @State private var draft = ""
    @State private var saveTask: Task<Void, Never>?
    @FocusState private var replyFocused: Bool

    private var asker: Agent? { store.world.agent(session: ask.session) }
    private var willWake: Bool { store.willWake(ask) }

    var body: some View {
        let content = VStack(alignment: .leading, spacing: 12) {
            who
            Text(ask.title ?? "(untitled)").font(.title3.weight(.semibold))
                .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            MarkdownView(source: ask.body ?? "").fixedSize(horizontal: false, vertical: true)
            if ask.isOpen { openControls } else { closedControls }
        }
        .padding(18)
        .frame(maxWidth: 820, alignment: .leading)
        Group { if isSnapshot { content } else { ScrollView { content } } }
            .onAppear { draft = ask.isOpen ? (ask.answer ?? "") : "" }
            .background {
                if ask.isOpen, ask.type != "notify" {
                    Button("") { replyFocused = true }.keyboardShortcut("r", modifiers: .command).hidden()
                }
            }
    }

    private var who: some View {
        HStack(spacing: 6) {
            BotIcon(kind: ask.kind ?? "claude", status: asker?.state ?? .waiting, size: 16)
            Text(asker?.name ?? ask.kind ?? "agent").font(.callout.weight(.semibold))
            Text("\(store.world.label(ws: ask.ws)) · \(asker?.state.label ?? "session ended")")
                .font(Theme.mono).foregroundStyle(Theme.muted)
            Chip(text: "#\(ask.id)")
            if let u = ask.urgency { Chip(text: u, color: Theme.urgency(u)) }
            if ask.isBlocking { Chip(text: "▹ waiting on you", color: Theme.thinking) }
            if let m = ask.estimate_min, m > 0 { Chip(text: "~\(Int(m))m of you") }
            if let c = ask.created { Chip(text: fmtAge(Date().timeIntervalSince1970 - c) + " ago") }
            if ask.revisionCount > 0, let r = ask.revised_at {
                Chip(text: "revised \(ask.revisionCount > 1 ? "×\(ask.revisionCount) " : "")\(fmtAge(Date().timeIntervalSince1970 - r)) ago",
                     color: Theme.primary)
                    .help("The agent updated this card instead of posting another (one card per agent).")
            }
            if let n = ask.note, !n.isEmpty { Chip(text: "note: \(n)", color: Theme.primary) }
            Spacer()
            if ask.isOpen {
                Button { onMove(ask.id, -1) } label: { Image(systemName: "chevron.up") }
                    .buttonStyle(.bsIcon).disabled(order.first == ask.id).help("Move up the queue")
                Button { onMove(ask.id, 1) } label: { Image(systemName: "chevron.down") }
                    .buttonStyle(.bsIcon).disabled(order.last == ask.id).help("Move down the queue")
            }
        }
    }

    @ViewBuilder private var openControls: some View {
        if ask.type == "notify" {
            HStack(spacing: 6) {
                Button { store.run(["asks", "dismiss", String(ask.id)]) } label: { KeyLabel("Got it", key: "⌘E") }
                    .buttonStyle(.bsPrimary)
                    .keyboardShortcut("e", modifiers: .command)
                jumpButton
            }
        } else {
            if let opts = ask.options, !opts.isEmpty {
                FlowRow(spacing: 6) {
                    ForEach(Array(opts.enumerated()), id: \.offset) { i, o in
                        Button { submit(o) } label: { KeyLabel(o, key: i < 9 ? "⌘\(i + 1)" : nil) }
                            .buttonStyle(.bs)
                            .commandKey(i < 9 ? Character("\(i + 1)") : nil)
                    }
                }
            }
            replyBox
            // Actions (keyed) on the left; notes — a status for the agent,
            // not an answer — set apart on the right, or below when narrow.
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 6) { actions; Spacer(minLength: 16); notes }
                VStack(alignment: .leading, spacing: 8) { actions; notes }
            }
        }
    }

    private var closedControls: some View {
        HStack {
            Text("Answer: " + ((ask.answer ?? "").isEmpty ? "(acknowledged)" : ask.answer!))
                .font(.callout).foregroundStyle(Theme.muted).textSelection(.enabled)
            Spacer()
            Button("Reopen") { store.run(["asks", "reopen", String(ask.id)]) }.buttonStyle(.bs)
        }
    }

    private var actions: some View {
        HStack(spacing: 6) {
            Button { submit(draft) } label: { KeyLabel(willWake ? "Trigger" : "Enqueue", key: "⌘↵") }
                .buttonStyle(.bsPrimary)
                .keyboardShortcut(.return, modifiers: .command)
                .help(willWake ? "The agent is idle: answer and wake it."
                               : "The agent collects this at its next turn (or its blocking call returns it).")
            jumpButton
            Button { store.run(["asks", "dismiss", String(ask.id)]) } label: { KeyLabel("Dismiss", key: "⌘E") }
                .buttonStyle(.bs)
                .keyboardShortcut("e", modifiers: .command)
        }
        .fixedSize()
    }

    private var notes: some View {
        HStack(spacing: 5) {
            Text("Note").font(.caption).foregroundStyle(Theme.muted)
            ForEach(["working on it", "later", "your call", "need detail"], id: \.self) { tag in
                Button { store.run(["asks", "note", String(ask.id), tag]) } label: {
                    Text(tag).font(.caption).lineLimit(1)
                        .foregroundStyle(ask.note == tag ? Theme.primary : Theme.fg)
                        .padding(.horizontal, 8).padding(.vertical, 3)
                        .background(Capsule().fill(Theme.surface))
                        .overlay(Capsule().stroke(ask.note == tag ? Theme.primary : Theme.line))
                }
                .buttonStyle(.plain)
                .help("Tell the agent where this stands, without answering it")
            }
        }
        .fixedSize()
    }

    // Jump needs a LIVE tracked asker: an ask can outlive its session, or
    // carry an empty session when the poster's identity didn't resolve.
    private var jumpButton: some View {
        Button { store.jump(ask) } label: { KeyLabel("Jump", key: "⌘G") }
            .keyboardShortcut("g", modifiers: .command)
            .buttonStyle(.bs).disabled(asker == nil)
            .help(asker == nil ? "The asking session has ended or was never tracked, so there is no window to jump to."
                               : "Jump to the asking agent's window and clear this from the queue")
    }

    /// The reply box. Offscreen (--snapshot) the native editor can't draw, so
    /// a static stand-in shows the draft instead.
    @ViewBuilder private var replyBox: some View {
        Group {
            if isSnapshot {
                Text(draft.isEmpty ? "Reply… (⌘R to focus, ⌘↵ to send). Drafts save as you type." : draft)
                    .font(.system(.callout, design: .monospaced))
                    .foregroundStyle(draft.isEmpty ? Theme.muted : Theme.fg)
                    .frame(maxWidth: .infinity, minHeight: 64, alignment: .topLeading)
                    .padding(8)
            } else {
                TextEditor(text: $draft)
                    .font(.system(.callout, design: .monospaced))
                    .frame(minHeight: 64)
                    .scrollContentBackground(.hidden)
                    .padding(4)
                    .focused($replyFocused)
                    .onExitCommand { replyFocused = false }
                    .onChange(of: draft) { _, text in autosave(text) }
            }
        }
        .background(RoundedRectangle(cornerRadius: 7).fill(Theme.term))
        .overlay(RoundedRectangle(cornerRadius: 7).stroke(replyFocused ? Theme.primary : Theme.line))
    }

    /// Draft auto-save: `asks reply` WITHOUT completing (a blocked asker stays
    /// parked; a peeking agent sees the draft). Debounced like the panel.
    private func autosave(_ text: String) {
        saveTask?.cancel()
        let id = ask.id
        saveTask = Task {
            try? await Task.sleep(for: .milliseconds(1500))
            guard !Task.isCancelled else { return }
            store.run(["asks", "reply", String(id), text])
        }
    }

    private func submit(_ text: String) {
        saveTask?.cancel()
        store.submit(ask, text)
    }
}

/// A button label with its keyboard shortcut as a keycap after it — the one
/// way every shortcut is shown, so they read the same everywhere.
struct KeyLabel: View {
    var title: String
    var key: String?
    init(_ title: String, key: String?) { self.title = title; self.key = key }

    var body: some View {
        HStack(spacing: 7) {
            Text(title).lineLimit(1)
            if let key {
                Text(key)
                    .font(.system(size: 10, weight: .medium, design: .monospaced))
                    .padding(.horizontal, 4).padding(.vertical, 1)
                    .overlay(RoundedRectangle(cornerRadius: 3).stroke(.secondary.opacity(0.6), lineWidth: 1))
                    .opacity(0.75)
            }
        }
        .fixedSize()
    }
}

extension View {
    /// ⌘<key> when there is a key; nothing otherwise (options past the 9th).
    @ViewBuilder func commandKey(_ key: Character?) -> some View {
        if let key { keyboardShortcut(KeyEquivalent(key), modifiers: .command) } else { self }
    }
}

/// Buttons that wrap onto further lines instead of overflowing.
struct FlowRow: Layout {
    var spacing: CGFloat = 6
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let rows = arrange(proposal.width ?? .infinity, subviews)
        return CGSize(width: rows.map(\.width).max() ?? 0,
                      height: rows.map(\.height).reduce(0, +) + spacing * CGFloat(max(rows.count - 1, 0)))
    }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in arrange(bounds.width, subviews) {
            var x = bounds.minX
            for i in row.items {
                let s = subviews[i].sizeThatFits(.unspecified)
                subviews[i].place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(s))
                x += s.width + spacing
            }
            y += row.height + spacing
        }
    }
    private func arrange(_ width: CGFloat, _ subviews: Subviews) -> [(items: [Int], width: CGFloat, height: CGFloat)] {
        var rows: [(items: [Int], width: CGFloat, height: CGFloat)] = []
        var cur: (items: [Int], width: CGFloat, height: CGFloat) = ([], 0, 0)
        for i in subviews.indices {
            let s = subviews[i].sizeThatFits(.unspecified)
            let w = cur.items.isEmpty ? s.width : cur.width + spacing + s.width
            if w > width, !cur.items.isEmpty { rows.append(cur); cur = ([i], s.width, s.height) }
            else { cur = (cur.items + [i], w, max(cur.height, s.height)) }
        }
        if !cur.items.isEmpty { rows.append(cur) }
        return rows
    }
}

/// The Switchboard as a matrix: a precise alternative to drawing links on
/// the Board. Links are two-way and never transitive; only named agents can
/// be linked.
struct LinksView: View {
    @Environment(Store.self) private var store

    var body: some View {
        let w = store.world
        let named = w.allAgents.filter { $0.name != nil }
        let unnamed = w.allAgents.count - named.count
        VStack(alignment: .leading, spacing: 10) {
            Text("Links are private, two-way and not transitive: if A↔B and B↔C, A and C still can't talk.")
                .font(.callout).foregroundStyle(Theme.muted)
            if unnamed > 0 {
                Text("\(unnamed) live agent\(unnamed == 1 ? " hasn't" : "s haven't") picked a name yet (agents call set_name), so \(unnamed == 1 ? "it" : "they") can't be linked.")
                    .font(.caption).foregroundStyle(Theme.primary)
            }
            if named.count < 2 {
                ContentUnavailableView("Two named agents are needed to make a link", systemImage: "point.3.connected.trianglepath.dotted")
            } else {
                Grid(alignment: .center, horizontalSpacing: 0, verticalSpacing: 0) {
                    GridRow {
                        Color.clear.gridCellUnsizedAxes([.horizontal, .vertical])
                        ForEach(named) { b in header(b, w) }
                    }
                    ForEach(named) { a in
                        GridRow {
                            rowHeader(a, w)
                            ForEach(named) { b in cell(a, b, w) }
                        }
                    }
                }
                .overlay(Rectangle().stroke(Theme.line))
            }
            Spacer()
        }
    }

    private func header(_ a: Agent, _ w: World) -> some View {
        VStack(spacing: 1) {
            Text(a.name ?? "").font(.caption.weight(.semibold))
            Text(w.label(ws: a.ws)).font(Theme.mono).foregroundStyle(Theme.muted)
        }
        .padding(6).frame(minWidth: 90)
        .background(Theme.surface).border(Theme.line)
    }

    private func rowHeader(_ a: Agent, _ w: World) -> some View {
        HStack(spacing: 6) {
            Circle().fill(Theme.status(a.state)).frame(width: 7, height: 7)
            VStack(alignment: .leading, spacing: 1) {
                Text(a.name ?? "").font(.caption.weight(.semibold))
                Text("\(w.label(ws: a.ws)) · \(w.unread(a)) unread").font(Theme.mono).foregroundStyle(Theme.muted)
            }
        }
        .padding(6).frame(minWidth: 140, alignment: .leading)
        .background(Theme.surface).border(Theme.line)
    }

    @ViewBuilder private func cell(_ a: Agent, _ b: Agent, _ w: World) -> some View {
        if a.session == b.session {
            Text("—").foregroundStyle(Theme.muted).frame(minWidth: 90, minHeight: 38).border(Theme.line)
        } else {
            Toggle("", isOn: Binding(
                get: { w.linked(a, b) },
                set: { on in
                    store.run(["comms", on ? "link" : "unlink",
                               "--a-workspace", w.label(ws: a.ws), "--a-name", a.name ?? "",
                               "--b-workspace", w.label(ws: b.ws), "--b-name", b.name ?? ""])
                }))
            .toggleStyle(BSCheckbox()).labelsHidden()
            .frame(minWidth: 90, minHeight: 38).border(Theme.line)
            .help("Link \(a.name ?? "") and \(b.name ?? "")")
        }
    }
}
