import Foundation
import Testing
@testable import RightKitLLM

@MainActor @Test func freeImportOverTheCapChangesNothing() {
    let suite = NSTemporaryDirectory() + "rightkit.text-rules.\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let controller = UserTextRulesController(store: UserTextRulesStore(defaults: defaults), isPro: { false })
    let csv = (0...UserTextRules.freeVocabularyCap).map { "term\($0)" }.joined(separator: "\n")
    let result = controller.importVocabularyCSV(csv)
    #expect(result == .proRequired(needed: UserTextRules.freeVocabularyCap + 1, currentCap: UserTextRules.freeVocabularyCap))
    #expect(controller.rules.vocabulary.isEmpty)
}

@MainActor @Test func aSnippetNeedsBothTexts() {
    #expect(UserTextRulesController.canAddSnippet(trigger: "sig", replacement: "Regards"))
    #expect(!UserTextRulesController.canAddSnippet(trigger: " \n", replacement: "Regards"))
    #expect(!UserTextRulesController.canAddSnippet(trigger: "sig", replacement: " "))
}
