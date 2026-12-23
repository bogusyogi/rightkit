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

@MainActor private final class Entitlement { var isPro = true }

@MainActor @Test func aLongListSavedWithTheEntitlementSurvivesWithoutIt() {
    let suite = NSTemporaryDirectory() + "rightkit.text-rules.\(UUID().uuidString)"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let store = UserTextRulesStore(defaults: defaults)
    let entitlement = Entitlement()
    let controller = UserTextRulesController(store: store, isPro: { entitlement.isPro })
    let count = UserTextRules.freeVocabularyCap + 50
    controller.importVocabularyCSV((0..<count).map { "term\($0)" }.joined(separator: "\n"))
    #expect(store.load().vocabulary.count == count)

    entitlement.isPro = false
    #expect(UserTextRulesController(store: store, isPro: { false }).rules.vocabulary.count == count)
    controller.addSnippet(trigger: "sig", replacement: "Regards")
    #expect(store.load().vocabulary.count == count)
    controller.addVocabularyTerm("extra")
    #expect(store.load().vocabulary.count == count)
    #expect(controller.importVocabularyCSV("another") == .proRequired(needed: 1, currentCap: UserTextRules.freeVocabularyCap))
    controller.removeVocabularyTerm("extra")
    #expect(store.load().vocabulary.count == count - 1)
}

@Test func replacementTextIsInsertedAsWritten() {
    let rules = UserTextRules(snippets: [
        TextSnippetRule(trigger: "price", replacement: "$5"),
        TextSnippetRule(trigger: "folder", replacement: #"C:\notes"#),
    ])
    #expect(UserTextRuleApplier.apply("price folder", rules: rules) == #"$5 C:\notes"#)
}

@Test func vocabularyCasingFindsTermsInsidePunctuation() {
    let out = UserTextRuleApplier.applyVocabularyCasing(
        "use c++, asp.net and (right kit) not kitten",
        vocabulary: ["C++", ".NET", "Right Kit", "Kit", "Unsaid", "++"])
    #expect(out == "use C++, asp.net and (Right Kit) not kitten")
}
