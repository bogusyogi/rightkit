import Combine
import Foundation

/// Editable vocabulary and snippets over `UserTextRulesStore`, capped by the host's entitlement.
@MainActor
public final class UserTextRulesController: ObservableObject {
    @Published public private(set) var rules: UserTextRules

    private let store: UserTextRulesStore
    private let isPro: @MainActor () -> Bool

    public init(store: UserTextRulesStore, isPro: @escaping @MainActor () -> Bool) {
        self.store = store
        self.isPro = isPro
        rules = store.load()
    }

    public var vocabularyCap: Int {
        isPro() ? UserTextRules.proVocabularyCap : UserTextRules.freeVocabularyCap
    }

    public var canImportUnlimitedVocabulary: Bool { isPro() }

    /// A full list takes no more words. A list saved under a larger cap stays as it is.
    public var isVocabularyFull: Bool { rules.vocabulary.count >= vocabularyCap }

    public var isSnippetListFull: Bool {
        rules.snippets.count >= (isPro() ? UserTextRules.proSnippetCap : UserTextRules.freeSnippetCap)
    }

    public func addVocabularyTerm(_ term: String) {
        guard !isVocabularyFull else { return }
        var next = rules
        next.vocabulary.insert(term, at: 0)
        save(next)
    }

    public func removeVocabularyTerm(_ term: String) {
        var next = rules
        next.vocabulary.removeAll { $0 == term }
        save(next)
    }

    public enum CSVImportResult: Equatable {
        case accepted(added: Int, total: Int, skipped: Int)
        case proRequired(needed: Int, currentCap: Int)
    }

    /// Without the entitlement an import over the cap changes nothing; with it, the overflow is skipped.
    @discardableResult
    public func importVocabularyCSV(_ csv: String) -> CSVImportResult {
        let parsed = UserTextRules.parseVocabularyCSV(csv)
        let isPro = self.isPro()
        let cap = isPro ? UserTextRules.proVocabularyCap : UserTextRules.freeVocabularyCap
        var known = Set(rules.vocabulary.map {
            $0.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
        })
        var fresh: [String] = []
        var skipped = 0
        for term in parsed {
            let key = term.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
            guard known.insert(key).inserted else { skipped += 1; continue }
            fresh.append(term)
        }
        let headroom = max(0, cap - rules.vocabulary.count)
        if fresh.count > headroom && !isPro {
            return .proRequired(needed: fresh.count, currentCap: cap)
        }
        let accepted = isPro ? Array(fresh.prefix(headroom)) : fresh
        let trimmedExtra = isPro ? max(0, fresh.count - accepted.count) : 0
        var next = rules
        next.vocabulary.append(contentsOf: accepted)
        save(next)
        return .accepted(added: accepted.count, total: rules.vocabulary.count, skipped: skipped + trimmedExtra)
    }

    /// A snippet needs both texts; blank ones are dropped when the rules are saved.
    public static func canAddSnippet(trigger: String, replacement: String) -> Bool {
        !trigger.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !replacement.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Whether the typed word can be added: there is room and it is not blank.
    public func canAdd(vocabularyTerm term: String) -> Bool {
        !isVocabularyFull && !term.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Whether the typed snippet can be added: there is room and both texts are filled.
    public func canAdd(snippetTrigger trigger: String, replacement: String) -> Bool {
        !isSnippetListFull && Self.canAddSnippet(trigger: trigger, replacement: replacement)
    }

    public func addSnippet(trigger: String, replacement: String) {
        guard !isSnippetListFull else { return }
        var next = rules
        next.snippets.insert(TextSnippetRule(trigger: trigger, replacement: replacement), at: 0)
        save(next)
    }

    public func removeSnippet(_ snippet: TextSnippetRule) {
        var next = rules
        next.snippets.removeAll { $0.id == snippet.id }
        save(next)
    }

    private func save(_ next: UserTextRules) {
        rules = next.normalized(isPro: true)
        store.save(rules)
    }
}
