#if os(macOS)
import AppKit
import Combine
import RightKitPresentation

public struct RightKitLauncherOutput: Equatable, Sendable {
    public let title: String
    public internal(set) var text: String
}

/// Where a session reports how long a keystroke took to show rows, to draw them and to find files.
public struct RightKitLauncherMeter {
    public enum Stage: Sendable { case rows, view, files }

    public var now: () -> UInt64
    /// Called as a keystroke is handled; the result is called when its rows are ready.
    public var began: () -> () -> Void
    public var record: (_ stage: Stage, _ since: UInt64) -> Void

    public init(now: @escaping () -> UInt64, began: @escaping () -> () -> Void,
                record: @escaping (Stage, UInt64) -> Void) {
        self.now = now
        self.began = began
        self.record = record
    }
}

public struct RightKitLauncherServices {
    public var index: RightKitAppIndex
    public var usage: RightKitLauncherUsage
    public var rates: RightKitCurrencyRateStore
    public var notes: RightKitNotes
    public var files: RightKitFileSearch
    public var icons: RightKitIconCache
    public var answers: RightKitLauncherAnswerSession
    public var meter: RightKitLauncherMeter

    public init(index: RightKitAppIndex, usage: RightKitLauncherUsage, rates: RightKitCurrencyRateStore,
                notes: RightKitNotes, files: RightKitFileSearch, icons: RightKitIconCache,
                answers: RightKitLauncherAnswerSession, meter: RightKitLauncherMeter) {
        self.index = index
        self.usage = usage
        self.rates = rates
        self.notes = notes
        self.files = files
        self.icons = icons
        self.answers = answers
        self.meter = meter
    }
}

/// What a launcher shows for the typed text, and what its keys do. A host subclasses it to add rows.
@MainActor
open class RightKitLauncherSession<Section: RightKitLauncherSections>: ObservableObject, RightKitLauncherKeyTarget {
    public typealias Row = RightKitLauncherItem<Section>

    @Published public var query = "" { didSet { if query != oldValue { queryChanged() } } }
    @Published private var list = RightKitLauncherList<Row>()
    @Published public private(set) var focusToken = 0
    @Published public private(set) var output: RightKitLauncherOutput?
    @Published public private(set) var iconsRevision = 0

    public var config = RightKitLauncherConfig() { didSet { related = nil } }
    public var options = RightKitLauncherOptions(currency: false, dictionary: true, shortcuts: true, calculator: true,
                                                 ask: .here, webEngine: .google)
    public var dismiss: () -> Void = {}
    public var onConfigChange: (RightKitLauncherConfig) -> Void = { _ in }
    /// Calls the engine's `launcher.related`; set while search by meaning is possible.
    public var relatedCall: (@MainActor (_ method: String, _ params: Data) async throws -> Data)?
    /// The user's switch for search by meaning. Off: nothing is read or sent.
    public var meaningSearch = false {
        didSet {
            guard oldValue, !meaningSearch, let call = relatedCall,
                  let off = try? JSONSerialization.data(withJSONObject: ["off": true]) else { return }
            relatedTask?.cancel()
            related = nil
            Task { _ = try? await call("launcher.related", off) }
        }
    }
    private var relatedTask: Task<Void, Never>?
    /// What can be found by meaning, read once per opening and again after a note or setting changes.
    private var related: RelatedSources?

    private struct RelatedSources {
        let texts: Task<RightKitLauncherRelatedTexts, Never>
        let snippets: [RightKitLauncherSnippet]
        let clipRows: [String: Row]
    }
    /// Puts a snippet's text into the app that was in front.
    public var pasteText: (String, NSRunningApplication?) -> Void = { _, _ in }
    public private(set) var previousApp: NSRunningApplication?

    private let words: any RightKitLauncherWords
    private let services: RightKitLauncherServices
    private let editor: RightKitLauncherNoteSession
    private let shortcuts = RightKitShortcuts()
    private let running = RightKitRunningAppsCache()
    private let definitions = RightKitLookupCache(lookup: { RightKitSystemDictionary.definition(of: $0) })
    private let pasteboardText = RightKitPasteboardTextCache()
    private var fileResults = RightKitFileResults()
    private var fileSearchStamp: UInt64 = 0
    private var keystrokeStamp: UInt64 = 0
    private var confirming: (@MainActor () -> Row)?
    private var subscriptions = Set<AnyCancellable>()

    public init(words: any RightKitLauncherWords, services: RightKitLauncherServices) {
        self.words = words
        self.services = services
        editor = RightKitLauncherNoteSession(store: services.notes)
        services.answers.objectWillChange
            .sink { [weak self] _ in self?.objectWillChange.send() }
            .store(in: &subscriptions)
        editor.objectWillChange
            .sink { [weak self] _ in self?.objectWillChange.send() }
            .store(in: &subscriptions)
        services.index.onUpdate = { [weak self] in self?.refresh() }
        services.rates.onUpdate = { [weak self] in self?.refresh() }
        shortcuts.onUpdate = { [weak self] in self?.refresh() }
        definitions.onFound = { [weak self] in self?.refresh() }
        services.icons.onLoad = { [weak self] in
            MainActor.assumeIsolated { self?.iconsRevision &+= 1 }
        }
    }

    // MARK: - What the host adds

    /// Rows after the commands.
    open func hostRows(_ text: String) -> [Row] { [] }

    /// Rows for the text after a clipboard prefix.
    open func clipboardRows(_ rest: String) -> [Row] { [] }

    /// Opens the clipboard's own view on one entry.
    open func openClip(_ id: String) {}

    /// The clipboard entries that may be found by meaning, asked for once per opening.
    open func relatedClips() -> [RightKitLauncherRelatedClip<Row>] { [] }

    // MARK: - State

    public var items: [Row] { list.items }
    public var itemsRevision: Int { list.revision }
    public var selected: Int {
        get { list.selected }
        set { list.selected = newValue }
    }
    public var tabTarget: Int? { list.tabTarget }
    public var chat: RightKitLauncherChatPanel? { services.answers.panel }
    public var answerEndRequest: Int { services.answers.endRequest }
    public func answerDocument(for panel: RightKitLauncherChatPanel) -> ResponseDocument? {
        services.answers.document(for: panel)
    }
    public func answerProvider(for panel: RightKitLauncherChatPanel) -> String? { services.answers.provider(for: panel) }
    public var editingNoteID: String? { editor.editingID }
    public var editorText: String {
        get { editor.text }
        set { editor.text = newValue }
    }
    public var isEditingNote: Bool { editingNoteID != nil }
    public var showsChat: Bool { chat != nil }
    public var showsOutput: Bool { output != nil }
    public var isConfirmingClear: Bool { confirming != nil }

    private var showsList: Bool { output == nil && editingNoteID == nil }
    private var typed: String { query.trimmingCharacters(in: .whitespaces) }

    public var selectedNotePreview: String? {
        guard showsList, let note = list.selectedRow?.note, !note.trashed,
              !note.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        else { return nil }
        return note.text
    }

    // MARK: - Showing

    public func prewarm() {
        services.index.refresh()
        services.usage.preload()
        services.answers.store.preload()
        services.rates.preload()
        services.notes.reloadIfChanged()
        _ = running.apps
        refreshAssistants()
    }

    public func warmDefaultRows(then done: @escaping () -> Void) {
        if typed.isEmpty, showsList { recompute(searchFiles: false, keepSelection: false) }
        services.icons.preload(items.compactMap(\.iconPath), then: done)
    }

    public func willShow(previousApp: NSRunningApplication?) {
        self.previousApp = previousApp
        closeEditor()
        if output != nil { output = nil }
        services.answers.reset()
        fileResults.clear()
        if !query.isEmpty { query = "" }
        related = nil
        if selected != 0 { selected = 0 }
        recompute(searchFiles: false, keepSelection: false)
    }

    open func didShow() {
        focusToken += 1
        services.notes.reloadIfChanged { [weak self] in
            self?.related = nil
            self?.refresh()
        }
        services.index.refresh()
        refreshAssistants()
    }

    public func didHide() {
        relatedTask?.cancel()
        related = nil
        services.files.cancel()
        services.notes.flushPending()
        DispatchQueue.main.async { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.services.icons.preload(self.defaultRows().compactMap(\.iconPath))
            }
        }
    }

    private func refreshAssistants() {
        RightKitChatGPTHandoff.refreshInstalled { [weak self] in
            guard let self, !self.typed.isEmpty else { return }
            self.refresh()
        }
    }

    // MARK: - Keys

    private func queryChanged() {
        let stamp = services.meter.now()
        let ended = services.meter.began()
        keystrokeStamp = stamp
        confirming = nil
        selected = 0
        recompute(keepSelection: false)
        services.meter.record(.rows, stamp)
        ended()
        startRelated()
    }

    private func startRelated() {
        relatedTask?.cancel()
        let text = typed
        guard meaningSearch, relatedCall != nil, showsList, !text.isEmpty else { return }
        relatedTask = Task { [weak self] in
            try? await Task.sleep(nanoseconds: 100_000_000)
            guard !Task.isCancelled else { return }
            await self?.findRelated(text)
        }
    }

    private func findRelated(_ text: String) async {
        guard let call = relatedCall, typed == text, showsList, confirming == nil else { return }
        let names = items.filter { $0.section != .assistant && $0.section != .web }.map(\.title)
        guard RightKitLauncherRelatedTexts.eligible(query: text, names: names) else { return }
        let sources = relatedSources()
        let texts = sources.texts
        let params = await Task.detached { await texts.value.params(query: text, names: names) }.value
        guard let params, !Task.isCancelled, typed == text,
              let data = try? await call("launcher.related", params),
              let answer = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any],
              let keys = answer["keys"] as? [String],
              !Task.isCancelled, typed == text, showsList, confirming == nil
        else { return }
        let shown = Set(items.map(\.title))
        list.append(keys.compactMap { relatedRow($0, from: sources) }.filter { !shown.contains($0.title) })
    }

    private func relatedSources() -> RelatedSources {
        if let related { return related }
        let notes = config.notesEnabled
            ? services.notes.live.prefix(500).map { (id: $0.id, text: $0.text) }
            : []
        let snippets = config.snippets
        let named = snippets.map { (name: $0.name, body: $0.body) }
        let clips = relatedClips()
        let clipTexts = clips.map {
            RightKitLauncherRelatedTexts.Clip(key: $0.key, body: $0.body, isPrivate: $0.isPrivate)
        }
        let texts = Task.detached(priority: .userInitiated) {
            RightKitLauncherRelatedTexts(notes: notes, snippets: named, clips: clipTexts)
        }
        let made = RelatedSources(
            texts: texts, snippets: snippets,
            clipRows: Dictionary(clips.map { ($0.key, $0.row) }, uniquingKeysWith: { first, _ in first }))
        related = made
        return made
    }

    /// The row of one found key. Built only for what the engine found.
    private func relatedRow(_ key: String, from sources: RelatedSources) -> Row? {
        if let row = sources.clipRows[key] { return row }
        if key.hasPrefix("note:") {
            guard let note = services.notes.note(String(key.dropFirst("note:".count))),
                  note.deletedAt == nil else { return nil }
            return noteRow(note).moved(to: .related)
        }
        guard key.hasPrefix("snippet:"), let position = Int(key.dropFirst("snippet:".count)),
              sources.snippets.indices.contains(position) else { return nil }
        let snippet = sources.snippets[position]
        let expanded = filled(RightKitSnippetNesting.expand(
            snippet.body, snippets: sources.snippets,
            visiting: [snippet.name.lowercased(), snippet.keyword.lowercased()].filter { !$0.isEmpty }),
            "argument", "")
        let firstLine = expanded.split(whereSeparator: { $0.isNewline }).first.map(String.init) ?? ""
        return Row(id: key, section: .related,
                   words.snippet(snippet.name, firstLine: String(firstLine.prefix(140)))) { [weak self] in
            guard let self else { return }
            self.pasteText(expanded, self.previousApp)
        }
    }

    /// The view drew the rows of the last keystroke.
    public func rowsDrawn() {
        guard keystrokeStamp != 0 else { return }
        services.meter.record(.view, keystrokeStamp)
        keystrokeStamp = 0
    }

    public func move(_ delta: Int) { list.move(delta) }

    @discardableResult
    public func tab(reverse: Bool = false) -> Bool { showsList && list.tab(reverse: reverse) }

    public func activate(_ position: Int? = nil) {
        guard showsList, chat == nil, let row = list.row(at: position ?? selected) else { return }
        if !row.keepsOpen { dismiss() }
        row.run()
    }

    public func activatePlain() {
        guard showsList, let plain = list.selectedRow?.runPlain else { return activate() }
        dismiss()
        plain()
    }

    public func openDetailOnSelected() {
        guard showsList, let id = list.selectedRow?.clipID else { return }
        dismiss()
        openClip(id)
    }

    public func quitSelected() {
        guard let app = list.selectedRow?.app else { return }
        running.quit(app) { [weak self] in self?.refresh() }
    }

    public func togglePinSelected() {
        if chat != nil {
            services.answers.togglePinOfOpen()
            return
        }
        guard let row = list.selectedRow else { return }
        if let id = row.chatID {
            guard let entry = services.answers.store.entry(id) else { return }
            services.answers.store.setPinned(id, !entry.pinned)
        } else if let note = row.note {
            guard !note.trashed else { return }
            services.notes.setPinned(note.id, !(services.notes.note(note.id)?.pinned ?? false))
        } else {
            guard let path = row.pinPath else { return }
            if let position = config.pinnedApps.firstIndex(of: path) {
                config.pinnedApps.remove(at: position)
            } else {
                config.pinnedApps.append(path)
            }
            onConfigChange(config)
            refresh()
            return
        }
        refresh()
        list.select(id: row.id)
    }

    // MARK: - Notes, answers and commands

    public func openEditor(_ id: String) {
        if editor.open(id) { focusToken += 1 }
    }

    public func closeEditor() {
        guard editor.close() else { return }
        related = nil
        focusToken += 1
        refresh()
    }

    public func deleteNote() {
        related = nil
        if editor.discard() {
            focusToken += 1
        } else {
            guard let note = list.selectedRow?.note else { return }
            if note.trashed { services.notes.restore(note.id) } else { services.notes.delete(note.id) }
        }
        refresh()
    }

    public func clearOutput() { output = nil }

    public func scrollAnswerToEnd() { services.answers.scrollToEnd() }

    public func closeChat() {
        if services.answers.close() { refresh() }
    }

    public func runCommand(_ command: RightKitLauncherCommand) {
        services.usage.record("command:" + command.name)
        output = RightKitLauncherOutput(title: command.name, text: words.commandRunning)
        RightKitShellCommand.run(command.command, words: words.shell) { [weak self] result in
            if self?.output?.title == command.name { self?.output?.text = result }
        }
    }

    /// Shows only `row` until it runs, the text changes or the person cancels. It is built again on
    /// every refresh, so it can say how much it would delete.
    public func confirm(_ row: @escaping @MainActor () -> Row) {
        confirming = row
        refresh()
    }

    public func cancelClearConfirmation() {
        confirming = nil
        refresh()
    }

    // MARK: - Rows

    /// Builds the rows again for the same text, without a new file search.
    public func refresh() { recompute(searchFiles: false) }

    private func recompute(searchFiles: Bool = true, keepSelection: Bool = true) {
        let before = keepSelection ? list.selectedRow?.id : nil
        compute(searchFiles: searchFiles)
        list.select(id: before)
    }

    private func compute(searchFiles: Bool) {
        let text = typed
        list.dropBlock()
        if searchFiles { services.files.cancel() }
        if let confirming {
            var row = confirming()
            let run = row.run
            row.run = { [weak self] in
                run()
                self?.confirming = nil
            }
            list.show([row])
            selected = 0
            return
        }
        if text.isEmpty {
            list.showIfChanged(defaultRows())
            return
        }
        if let rest = RightKitLauncherQuery.rest(of: text, after: words.clipboardPrefixes) {
            list.show(clipboardRows(rest))
            return
        }
        if config.notesEnabled, let rest = RightKitLauncherQuery.rest(of: text, after: words.notesPrefixes) {
            list.show(notesRows(rest))
            return
        }
        if options.ask != .off, let question = RightKitLauncherQuery.rest(of: text, after: words.askPrefixes) {
            list.show(assistantRows(question))
            return
        }

        let lowered = text.lowercased()
        if options.currency, [" to ", " in ", " as "].contains(where: { lowered.contains($0) }) {
            services.rates.refreshIfStale()
        }
        if searchFiles { startFileSearch(text) }
        var head = aliasRows(text) + answerRows(text) + openRows(text)
        let apps = appRows(text)
        let askFirst = options.ask != .off
            && RightKitLauncherQuery.readsAsQuestion(text, openers: words.questionOpeners)
            && !services.index.hasExactOrPrefix(text)
        let leading = askFirst ? askRows(text) : []
        head += leading
        head += apps
        var rest = quicklinkRows(text) + snippetRows(text) + noteMatchRows(text) + commandRows(text) + hostRows(text)
        rest += shortcutRows(text) + dictionaryRows(text, fallback: false)
        if head.count - leading.count + rest.count == 0 {
            rest += dictionaryRows(text, fallback: true)
        }
        let block = fileRows()
        if !askFirst, options.ask == .handoff { rest += askRows(text) }
        list.show(head: head, block: block, tail: rest + webSearchRows(text))
    }

    private func startFileSearch(_ text: String) {
        fileResults.narrow(to: text)
        fileSearchStamp = keystrokeStamp != 0 ? keystrokeStamp : services.meter.now()
        services.files.search(text, folders: config.fileFolders) { [weak self] hits, cut in
            guard let self, self.typed == text else { return }
            if text.count >= 2 { self.services.meter.record(.files, self.fileSearchStamp) }
            guard self.fileResults.accept(hits, cut: cut) else { return }
            self.list.replaceBlock(self.fileRows())
        }
    }

    private func defaultRows() -> [Row] {
        let pinned = Set(config.pinnedApps)
        let running = self.running.byPath
        let exists: (String) -> Bool = { FileManager.default.fileExists(atPath: $0) }
        let pins = config.pinnedApps.filter(exists).map {
            appRow(URL(fileURLWithPath: $0), .pinned, .pinned, pinned: true, app: running[$0])
        }
        let recent = services.usage.top(prefix: "app:", limit: 10).filter { !pinned.contains($0) && exists($0) }.prefix(6).map {
            appRow(URL(fileURLWithPath: $0), .apps, .recent, pinned: false, app: running[$0])
        }
        let open = self.running.apps.prefix(10).compactMap { app in
            app.bundleURL.map { appRow($0, .running, .running, pinned: pinned.contains($0.path), app: app) }
        }
        return pins + recent + open
    }

    private func appRow(_ url: URL, _ section: Section, _ place: RightKitLauncherAppPlace, pinned: Bool,
                        app: NSRunningApplication?) -> Row {
        let path = url.path
        let text = RightKitLauncherText(url.deletingPathExtension().lastPathComponent,
                                        words.appSubtitle(place, pinned: pinned, running: app != nil), words.appSymbol)
        var row = Row(id: "\(section.rawValue):\(path)", section: section, text, iconPath: path) { [weak self] in
            self?.services.usage.record("app:" + path)
            NSWorkspace.shared.open(url)
        }
        row.app = app
        row.pinPath = path
        return row
    }

    private func appRows(_ text: String) -> [Row] {
        var out: [Row] = []
        if text.lowercased() == words.quitAllPhrase {
            out.append(Row(id: "quit-all", section: .running, words.quitAll) { RightKitRunningApps.quitAll() })
        }
        let running = self.running.byPath
        let pinned = Set(config.pinnedApps)
        let usage = services.usage
        return out + services.index.matches(text, limit: 6) { usage.bonus(for: "app:" + $0.url.path) }.map { app in
            appRow(app.url, .apps, .match, pinned: pinned.contains(app.url.path), app: running[app.url.path])
        }
    }

    private func answerRows(_ text: String) -> [Row] {
        guard options.calculator else { return [] }
        if let conversion = RightKitConversion.evaluate(text, currencies: options.currency, rates: services.rates) {
            return [Row(id: "conv", section: .answer,
                        RightKitLauncherText(conversion.title, conversion.detail, words.conversionSymbol)) {
                RightKitLauncherActions.copy(conversion.copy)
            }]
        }
        guard let answer = RightKitCalculator.evaluate(text) else { return [] }
        return [Row(id: "calc", section: .answer, words.answer(answer, to: text)) { RightKitLauncherActions.copy(answer) }]
    }

    private func openRows(_ text: String) -> [Row] {
        switch RightKitLauncherQuery.openTarget(text) {
        case .url(let url)?:
            return [Row(id: "url", section: .open, words.openURL(text)) { NSWorkspace.shared.open(url) }]
        case .path(let url, let isDirectory)?:
            return [Row(id: "path", section: .open,
                        words.openPath(url.lastPathComponent, path: Self.abbreviate(url.path), isDirectory: isDirectory),
                        iconPath: url.path) { NSWorkspace.shared.open(url) }]
        case nil:
            return []
        }
    }

    /// The first four entries reached by what was typed, with the argument each one gets.
    private func reached<Entry>(_ text: String, _ entries: [Entry], keyword: KeyPath<Entry, String>,
                                name: KeyPath<Entry, String>, body: KeyPath<Entry, String>)
        -> [(position: Int, entry: Entry, label: String, argument: String)] {
        var out: [(position: Int, entry: Entry, label: String, argument: String)] = []
        for (position, entry) in entries.enumerated() where !entry[keyPath: body].isEmpty && out.count < 4 {
            let key = entry[keyPath: keyword], title = entry[keyPath: name]
            guard let argument = RightKitLauncherQuery.argument(text, keyword: key, name: title) else { continue }
            out.append((position, entry, title.isEmpty ? key : title, argument))
        }
        return out
    }

    private func filled(_ template: String, _ name: String, _ argument: String) -> String {
        RightKitLauncherTemplate.fill(template, [
            name: argument,
            "clipboard": template.contains("{clipboard}") ? pasteboardText.text() : "",
            "date": RightKitLauncherTemplate.today(),
        ])
    }

    private func quicklinkRows(_ text: String) -> [Row] {
        reached(text, config.quicklinks, keyword: \.keyword, name: \.name, body: \.template).map { hit in
            let target = filled(hit.entry.template, "query", RightKitURLText.encode(hit.argument))
            return Row(id: "quicklink:\(hit.position)", section: .quicklinks,
                       words.quicklink(hit.label, argument: hit.argument, target: target)) {
                RightKitLauncherActions.open(target)
            }
        }
    }

    private func snippetRows(_ text: String) -> [Row] {
        reached(text, config.snippets, keyword: \.keyword, name: \.name, body: \.body).map { hit in
            let nested = RightKitSnippetNesting.expand(
                hit.entry.body, snippets: config.snippets,
                visiting: [hit.entry.name.lowercased(), hit.entry.keyword.lowercased()].filter { !$0.isEmpty })
            let expanded = filled(nested, "argument", hit.argument)
            let firstLine = expanded.split(whereSeparator: { $0.isNewline }).first.map(String.init) ?? ""
            return Row(id: "snippet:\(hit.position)", section: .snippets,
                       words.snippet(hit.label, firstLine: String(firstLine.prefix(140)))) { [weak self] in
                guard let self else { return }
                self.pasteText(expanded, self.previousApp)
            }
        }
    }

    private func noteRow(_ note: RightKitNote, trashed: Bool = false) -> Row {
        var row = Row(id: "note:\(note.id)", section: .notes, words.note(note, trashed: trashed),
                      keepsOpen: true) { [weak self] in
            guard let self else { return }
            if trashed {
                self.services.notes.restore(note.id)
                self.refresh()
            } else {
                self.openEditor(note.id)
            }
        }
        row.note = Row.Note(id: note.id, text: note.text, pinned: !trashed && note.pinned, trashed: trashed)
        return row
    }

    private func notesRows(_ rest: String) -> [Row] {
        let notes = services.notes
        if rest.lowercased() == words.trashWord {
            let rows = notes.trashed.prefix(12).map { noteRow($0, trashed: true) }
            return rows.isEmpty ? [Row(id: "notes-empty", section: .notes, words.noDeletedNotes) {}] : rows
        }
        var out = [Row(id: "note-new", section: .notes, words.newNote(rest), keepsOpen: true) { [weak self] in
            self?.openEditor(notes.create(rest).id)
        }]
        out += notes.matching(rest, limit: 12).map { noteRow($0) }
        if rest.isEmpty, !notes.trashed.isEmpty {
            out.append(Row(id: "notes-trash", section: .notes, words.deletedNotes) {})
        }
        return out
    }

    private func noteMatchRows(_ text: String) -> [Row] {
        guard config.notesEnabled, text.count >= 2 else { return [] }
        return services.notes.matching(text, limit: 3).map { noteRow($0) }
    }

    private func assistantRows(_ question: String) -> [Row] {
        let history = options.ask == .here ? chatRows(matching: question) : []
        if question.isEmpty {
            return history.isEmpty ? [Row(id: "ask-hint", section: .assistant, words.askHint(options.ask)) {}] : history
        }
        return askRows(question) + history + webSearchRows(question)
    }

    private func askRows(_ question: String) -> [Row] {
        switch options.ask {
        case .off:
            return []
        case .here:
            return [Row(id: "ai-ask", section: .assistant, words.askHere(question), keepsOpen: true) { [weak self] in
                self?.services.answers.ask(question)
            }]
        case .handoff:
            var row = Row(id: "web-ask-chatgpt", section: .assistant,
                          words.handoff(question, hasApp: RightKitChatGPTHandoff.app != nil)) {
                RightKitChatGPTHandoff.ask(question)
            }
            row.isAction = true
            return [row]
        }
    }

    private func chatRows(matching text: String) -> [Row] {
        let wanted = text.lowercased()
        return services.answers.store.sorted.filter { entry in
            wanted.isEmpty || entry.question.lowercased().contains(wanted) || entry.answer.lowercased().contains(wanted)
        }.map { entry in
            var row = Row(id: "chat:\(entry.id)", section: .assistant, words.chat(entry), keepsOpen: true) { [weak self] in
                self?.services.answers.open(entry.id)
            }
            row.chatID = entry.id
            return row
        }
    }

    private func webSearchRows(_ text: String) -> [Row] {
        guard let engine = options.webEngine else { return [] }
        var row = Row(id: "web-search", section: .web, words.webSearch(text, engine: engine)) {
            RightKitWebSearch.open(text, engine: engine)
        }
        row.isAction = true
        return [row]
    }

    private func commandRows(_ text: String) -> [Row] {
        var out = reached(text, config.commands, keyword: \.keyword, name: \.name, body: \.command).map { hit in
            Row(id: "command:\(hit.position)", section: .commands, words.command(hit.label), keepsOpen: true) { [weak self] in
                self?.runCommand(hit.entry)
            }
        }
        let names = { (names: [String]) in
            text.count >= 2 && names.contains { RightKitAppIndex.score(text, $0) != nil }
        }
        if config.notesEnabled, names(words.notesCommand.names) {
            let types = words.notesCommand.types
            out.append(Row(id: "cmd:notes", section: .commands, words.notesCommandRow, keepsOpen: true) { [weak self] in
                self?.query = types
            })
        }
        if options.ask != .off, names(words.askCommand.names) {
            let types = words.askCommand.types
            out.append(Row(id: "cmd:ask", section: .commands, words.askCommandRow(options.ask), keepsOpen: true) { [weak self] in
                self?.query = types
            })
        }
        return out
    }

    private func aliasRows(_ text: String) -> [Row] {
        guard options.shortcuts else { return [] }
        shortcuts.refreshIfStale()
        let typed = text.lowercased()
        return config.shortcutAliases
            .filter { $0.alias.lowercased() == typed && shortcuts.names.contains($0.shortcut) }
            .map { shortcutRow($0.shortcut, alias: $0.alias) }
    }

    private func shortcutRows(_ text: String) -> [Row] {
        guard options.shortcuts, text.count >= 2 else { return [] }
        shortcuts.refreshIfStale()
        let typed = text.lowercased()
        let aliased = Set(config.shortcutAliases.filter { $0.alias.lowercased() == typed }.map(\.shortcut))
        return RightKitLauncherQuery.ranked(text, shortcuts.names.filter { !aliased.contains($0) }, limit: 4) { [$0] }.map { name in
            shortcutRow(name, alias: config.shortcutAliases.first(where: { $0.shortcut == name })?.alias)
        }
    }

    private func shortcutRow(_ name: String, alias: String?) -> Row {
        Row(id: "shortcut:\(name)", section: .shortcuts, words.shortcut(name, alias: alias)) { RightKitShortcuts.run(name) }
    }

    private func dictionaryRows(_ text: String, fallback: Bool) -> [Row] {
        guard options.dictionary else { return [] }
        var term: String?
        if text.lowercased().hasPrefix(words.definePrefix) {
            term = String(text.dropFirst(words.definePrefix.count)).trimmingCharacters(in: .whitespaces)
        } else if fallback, RightKitLauncherQuery.isShortTerm(text) {
            term = text
        }
        guard let word = term, !word.isEmpty else { return [] }
        let found = definitions.value(for: word)
        if fallback, (found ?? "").isEmpty { return [] }
        let line = found.map { String($0.replacingOccurrences(of: "\n", with: " ").prefix(140)) }
        return [Row(id: "define:\(word)", section: .dictionary, words.definition(word, found: line)) {
            RightKitSystemDictionary.open(word)
        }]
    }

    private func fileRows() -> [Row] {
        let rows = fileResults.hits.map { hit in
            Row(id: "file:\(hit.url.path)", section: .files,
                words.file(hit.url.lastPathComponent, folder: Self.abbreviate(hit.url.deletingLastPathComponent().path),
                           isDirectory: hit.isDirectory),
                iconPath: hit.url.path) { NSWorkspace.shared.open(hit.url) }
        }
        guard let cut = fileResults.cut else { return rows }
        return rows + [Row(id: "file:search-stopped-early", section: .files, words.searchCut(cut), keepsOpen: true) {}]
    }

    private static func abbreviate(_ path: String) -> String {
        (path as NSString).abbreviatingWithTildeInPath
    }
}
#endif
