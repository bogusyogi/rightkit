#if os(macOS)
import RightKitHotkeys

extension RightKitFnCommandTap {
    /// Runs the tap as one of the features that need Accessibility.
    public func feature(isWanted: @escaping () -> Bool) -> RightKitAccessibleFeatures.Feature {
        .init(isWanted: isWanted, sync: { self.sync(isWanted: $0) ? .settled : .retry }, stop: { self.stop() })
    }
}

extension RightKitTapFeatures {
    /// Runs the shared tap as one feature. `prepare` runs before each pass. A refused tap holds back the
    /// features listed after it.
    public func accessibleFeature(prepare: @escaping () -> Void) -> RightKitAccessibleFeatures.Feature {
        .init(isWanted: { self.isWanted }, sync: { _ in
            prepare()
            return self.sync() ? .settled : .halt
        }, stop: { self.stop() })
    }
}

extension RightKitFinderPathField {
    public func feature(isWanted: @escaping () -> Bool) -> RightKitAccessibleFeatures.Feature {
        .init(isWanted: isWanted, sync: { wanted in
            if wanted { self.start() } else if self.isRunning { self.stop() }
            return .settled
        }, stop: { self.stop() })
    }
}

extension RightKitAutoQuit {
    /// `bundleIDs` is read on each pass while the feature is wanted.
    public func feature(isWanted: @escaping () -> Bool,
                        bundleIDs: @escaping () -> [String]) -> RightKitAccessibleFeatures.Feature {
        .init(isWanted: isWanted, sync: { wanted in
            if wanted {
                self.start(bundleIDs: bundleIDs())
            } else if self.isRunning {
                self.stop()
            }
            return .settled
        }, stop: { if self.isRunning { self.stop() } })
    }
}
#endif
