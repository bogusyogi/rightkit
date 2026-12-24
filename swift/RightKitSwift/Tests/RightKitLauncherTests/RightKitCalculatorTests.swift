import XCTest
@testable import RightKitLauncher

final class RightKitCalculatorTests: XCTestCase {
    func testArithmetic() {
        XCTAssertEqual(RightKitCalculator.evaluate("2+3×4"), "14")
        XCTAssertEqual(RightKitCalculator.evaluate("2^3^2"), "512")
        XCTAssertEqual(RightKitCalculator.evaluate("1,000 / 8"), "125")
        XCTAssertEqual(RightKitCalculator.evaluate("sqrt(16)+50%"), "4.5")
        XCTAssertEqual(RightKitCalculator.evaluate("2*3**2"), "18")
        XCTAssertEqual(RightKitCalculator.evaluate("2**3**2"), "512")
        XCTAssertEqual(RightKitCalculator.evaluate("-2^2"), "-4")
        XCTAssertEqual(RightKitCalculator.evaluate("(-2)**2"), "4")
        XCTAssertEqual(RightKitCalculator.evaluate("2^-1"), "0.5")
        XCTAssertEqual(RightKitCalculator.evaluate("3*-2"), "-6")
        XCTAssertNil(RightKitCalculator.evaluate("2***3"))
        XCTAssertNil(RightKitCalculator.evaluate("42"))
        XCTAssertNil(RightKitCalculator.evaluate("1/0"))
        XCTAssertNil(RightKitCalculator.evaluate("safari"))
    }

    @MainActor
    func testUnitAndCurrencyConversion() {
        let rates = Rates()
        XCTAssertEqual(RightKitConversion.evaluate("1 km to m", currencies: false, rates: rates)?.title, "1000.00 m")
        XCTAssertEqual(RightKitConversion.evaluate("100 c to f", currencies: false, rates: rates)?.title, "212.00 f")
        XCTAssertNil(RightKitConversion.evaluate("1 km to kg", currencies: true, rates: rates))
        XCTAssertEqual(RightKitConversion.evaluate("10 usd to eur", currencies: true, rates: rates)?.title, "5.00 EUR")
        XCTAssertNil(RightKitConversion.evaluate("10 usd to eur", currencies: false, rates: rates))
    }

    @MainActor
    private final class Rates: RightKitCurrencyRates {
        var date: Date? { Date(timeIntervalSince1970: 0) }
        var coinDate: Date? { nil }
        func perUSD(_ code: String) -> Double? { code == "EUR" ? 0.5 : nil }
        func usdPerCoin(_ symbol: String) -> Double? { nil }
        func isCoin(_ symbol: String) -> Bool { false }
    }
}
