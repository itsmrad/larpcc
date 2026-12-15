import SwiftUI
import LarpModel

// D72: each profile's initials on its provider logo, inside LarpCC only.

/// Badge colours, all dark enough for white initials (at least 4.5:1).
enum BadgeColor: String, CaseIterable, Identifiable {
    case blue, purple, pink, red, orange, green, teal, gray
    var id: String { rawValue }
    var title: String { rawValue.capitalized }
    var color: Color {
        switch self {
        case .blue: return Color(red: 0.10, green: 0.33, blue: 0.75)
        case .purple: return Color(red: 0.42, green: 0.22, blue: 0.70)
        case .pink: return Color(red: 0.70, green: 0.16, blue: 0.42)
        case .red: return Color(red: 0.70, green: 0.15, blue: 0.15)
        case .orange: return Color(red: 0.62, green: 0.29, blue: 0.0)
        case .green: return Color(red: 0.11, green: 0.44, blue: 0.22)
        case .teal: return Color(red: 0.0, green: 0.40, blue: 0.45)
        case .gray: return Color(red: 0.33, green: 0.33, blue: 0.36)
        }
    }

    /// A stable default per profile ID, so profiles look different without any setup.
    static func defaultFor(_ id: String) -> BadgeColor {
        let all = allCases
        return all[(Int(id) ?? id.unicodeScalars.reduce(0) { $0 + Int($1.value) }) % all.count]
    }
}

/// What a profile's badge shows.
struct BadgeStyle: Equatable {
    let initials: String
    let color: BadgeColor
}

/// Customized initials and colours, keyed by the immutable profile ID (app storage; nothing
/// in the profile folder or the registry changes).
enum ProfileBadges {
    static let key = "profileBadges"

    static func load() -> [String: [String: String]] {
        UserDefaults.standard.dictionary(forKey: key) as? [String: [String: String]] ?? [:]
    }

    static func save(_ value: [String: [String: String]]) {
        UserDefaults.standard.set(value, forKey: key)
    }
}

extension AppStore {
    func badge(for profile: Profile) -> BadgeStyle {
        let custom = badgeOverrides[profile.id] ?? [:]
        return BadgeStyle(initials: custom["initials"].flatMap(ProfileInitials.clean) ?? ProfileInitials.derive(profile.name),
                          color: custom["color"].flatMap(BadgeColor.init(rawValue:)) ?? .defaultFor(profile.id))
    }
}

/// Initials in a small rounded badge at the logo's lower trailing corner.
struct InitialsBadge: View {
    let style: BadgeStyle
    var height: CGFloat = 12

    var body: some View {
        Text(style.initials)
            .font(.system(size: height * 0.7, weight: .bold, design: .rounded))
            .foregroundStyle(.white)
            .lineLimit(1)
            .minimumScaleFactor(0.6)
            .padding(.horizontal, height * 0.22)
            .frame(minWidth: height, minHeight: height, maxHeight: height)
            .background(Capsule().fill(style.color.color))
            .overlay(Capsule().strokeBorder(Color(nsColor: .windowBackgroundColor), lineWidth: 1))
            .fixedSize()
            .accessibilityHidden(true)
    }
}

extension View {
    /// Puts a profile's initials badge over its provider logo.
    func initialsBadge(_ style: BadgeStyle, height: CGFloat) -> some View {
        overlay(alignment: .bottomTrailing) {
            InitialsBadge(style: style, height: height)
                .offset(x: height * 0.35, y: height * 0.3)
        }
    }
}
