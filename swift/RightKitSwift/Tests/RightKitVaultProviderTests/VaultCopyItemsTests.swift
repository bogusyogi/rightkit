import XCTest
@testable import RightKitVaultProvider


final class VaultCopyItemsTests: XCTestCase {
    func testCardFillDecodesWithoutASecurityCode() throws {
        let number = ["4000", "0000", "0000", "0002"].joined()
        let json = Data("{\"cardholder\":\"A Person\",\"number\":\"\(number)\",\"expiry\":\"12/30\",\"cvc\":null}".utf8)
        let card = try JSONDecoder().decode(CardFill.self, from: json)
        XCTAssertEqual(card.number, number)
        XCTAssertNil(card.cvc)
    }

    func testCardFillIsRedactedWhenPrinted() {
        let card = CardFill(cardholder: "A Person", number: "4000", expiry: "12/30", cvc: "123")
        XCTAssertEqual("\(card)", "CardFill(redacted)")
        XCTAssertFalse(String(reflecting: card).contains("123"))
    }

    func testAddressFillReadsSnakeCaseAndANullSecondLine() throws {
        let json = Data(("{\"lines\":[\"1 Road\",\"Town AB1\"],\"line1\":\"1 Road\",\"line2\":null,\"city\":\"Town\","
            + "\"region\":\"\",\"postal_code\":\"AB1\",\"country\":\"GB\"}").utf8)
        let address = try JSONDecoder().decode(AddressFill.self, from: json)
        XCTAssertNil(address.line2)
        XCTAssertEqual(address.postalCode, "AB1")
        XCTAssertEqual(address.lines.count, 2)
    }

    func testFillItemsDecodesCardsAndAddressesWithoutANumber() throws {
        let json = Data(("{\"cards\":[{\"record_id\":\"r1\",\"title\":\"Card\",\"cardholder\":\"A Person\","
            + "\"last_four\":\"0002\"}],\"addresses\":[{\"record_id\":\"r1\",\"title\":\"Card\",\"address_id\":\"a1\","
            + "\"lines\":[\"1 Road\"]}]}").utf8)
        let items = try JSONDecoder().decode(FillItems.self, from: json)
        XCTAssertEqual(items.cards.first?.lastFour, "0002")
        XCTAssertEqual(items.addresses.first?.addressID, "a1")
    }

    func testGenerationOptionsOmitTheMembersLeftNil() throws {
        let data = try JSONEncoder().encode(PasswordGenerationOptions(length: 20, avoidAmbiguous: true, minDigits: 2))
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(Set(object.keys), Set(["length", "avoid_ambiguous", "min_digits"]))
        XCTAssertEqual(object["length"] as? Int, 20)
    }
}
