import LarpModel

enum SetupBinding {
    /// Live Claude.app can be chosen only after the one-time "not verified yet" confirmation
    /// (D66b); sample data keeps it open.
    static func desktopBindingClosed(provider: Provider, isFixture: Bool, unverified: Bool) -> Bool {
        provider == .claude && !isFixture && !unverified
    }
}
