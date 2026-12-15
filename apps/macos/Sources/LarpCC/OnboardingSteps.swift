import LarpModel

enum SetupBinding {
    /// Live Claude.app binding stays closed until its launch is qualified; sample data keeps it open.
    static func desktopBindingClosed(provider: Provider, isFixture: Bool) -> Bool {
        provider == .claude && !isFixture
    }
}
