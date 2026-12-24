import Foundation

/// A card that can hold a place several cards share, and hears the answers given there.
@MainActor
public protocol RightKitPlaceCard<Choice>: AnyObject {
    associatedtype Choice
    /// Whether the card is on screen in the shared place now.
    func handlesCard() -> Bool
    func handleCardChoice(_ choice: Choice)
    func handleCardHover(_ on: Bool)
    /// Another card was drawn over this one.
    func slotChanged()
}

extension RightKitPlaceCard {
    public func slotChanged() {}
}

/// One place on screen shared by cards in order of precedence: the first that holds it gets the answer.
@MainActor
public final class RightKitCardPlace<Card, Choice> {
    private let cards: [any RightKitPlaceCard<Choice>]
    private let draw: (Card?) -> Bool

    /// `draw` draws the card, or removes it for nil, and answers whether it is on screen.
    public init(cards: [any RightKitPlaceCard<Choice>], draw: @escaping (Card?) -> Bool) {
        self.cards = cards
        self.draw = draw
    }

    /// Draws the card and tells the cards it takes the place from.
    public func present(_ card: Card?, takingFrom others: [any RightKitPlaceCard<Choice>] = []) -> Bool {
        let drawn = draw(card)
        if drawn { others.forEach { $0.slotChanged() } }
        return drawn
    }

    private var holder: (any RightKitPlaceCard<Choice>)? { cards.first { $0.handlesCard() } }

    /// False when none of the cards holds the place.
    public func choose(_ choice: Choice) -> Bool {
        guard let holder else { return false }
        holder.handleCardChoice(choice)
        return true
    }

    /// False when none of the cards holds the place.
    public func hover(_ on: Bool) -> Bool {
        guard let holder else { return false }
        holder.handleCardHover(on)
        return true
    }
}
