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
        rules = store.load(isPro: isPro())
    }

    public var vocabularyCap: Int {
        isPro() ? UserTextRules.proVocabularyCap : UserTextRules.freeVocabularyCap
    }

    public var canImportUnlimitedVocabulary: Bool { isPro() }

    public func addVocabularyTerm(_ term: String) {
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
        let existing = Set(rules.vocabulary.map {
            $0.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
        })
        var fresh: [String] = []
        var skipped = 0
        for term in parsed {
            let key = term.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
            if existing.contains(key) { skipped += 1; continue }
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
        let normalized = next.normalized(isPro: isPro)
        rules = normalized
        store.save(normalized, isPro: isPro)
        return .accepted(added: accepted.count, total: normalized.vocabulary.count, skipped: skipped + trimmedExtra)
    }

    /// A snippet needs both texts; blank ones are dropped when the rules are saved.
    public static func canAddSnippet(trigger: String, replacement: String) -> Bool {
        !trigger.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !replacement.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public func addSnippet(trigger: String, replacement: String) {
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
        let isPro = self.isPro()
        let normalized = next.normalized(isPro: isPro)
        rules = normalized
        store.save(normalized, isPro: isPro)
    }
}
