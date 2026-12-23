public enum ChartScale {
    /// The largest value, held above zero so it can divide.
    public static func ceiling(_ values: [Double]) -> Double {
        max(values.max() ?? 0, 0.0001)
    }
}
