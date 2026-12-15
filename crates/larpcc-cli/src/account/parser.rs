use super::Account;

// A parser belongs to one reviewed row, never to a provider in general.
pub(crate) type Parser = fn(Option<i32>, &[u8], &[u8]) -> Account;

/// Stage 29 unverified status: the exit code alone decides; output is dropped unread.
pub(crate) fn exit_code(code: Option<i32>, _stdout: &[u8], _stderr: &[u8]) -> Account {
    match code {
        Some(0) => Account::SignedIn {
            email: None,
            plan: None,
        },
        Some(1) => Account::SignedOut,
        _ => Account::Unknown,
    }
}

/// Stage 29 unverified Claude status: `claude auth status` prints JSON by default.
/// The exit code still decides the state; only the allowlisted `email` and
/// `subscriptionType` strings are taken, through the stage 14 bounds, and an
/// explicit `loggedIn: false` means signed out. Anything else, including JSON with a
/// duplicate key at any depth, is left null.
pub(crate) fn claude_auth_status(code: Option<i32>, stdout: &[u8], stderr: &[u8]) -> Account {
    let account = exit_code(code, stdout, stderr);
    if !matches!(account, Account::SignedIn { .. }) {
        return account;
    }
    let Some(serde_json::Value::Object(value)) = crate::remote::unique_json(stdout) else {
        return account;
    };
    if value.get("loggedIn") == Some(&serde_json::Value::Bool(false)) {
        return Account::SignedOut;
    }
    let text = |key: &str| value.get(key).and_then(serde_json::Value::as_str);
    Account::SignedIn {
        email: text("email").and_then(email),
        plan: text("subscriptionType").and_then(plan),
    }
}

/// Stage 14 email bound: one `@`, printable ASCII, 64 and 253 byte parts.
pub(crate) fn email(email: &str) -> Option<String> {
    let (local, domain) = email.split_once('@')?;
    (valid_email_part(local, 64) && valid_email_part(domain, 253)).then(|| email.to_owned())
}

/// Stage 14 plan bound: 1 to 64 printable ASCII bytes, no outer spaces.
pub(crate) fn plan(plan: &str) -> Option<String> {
    (!plan.is_empty()
        && plan.len() <= 64
        && !plan.starts_with(' ')
        && !plan.ends_with(' ')
        && plan.bytes().all(|byte| (b' '..=b'~').contains(&byte)))
    .then(|| plan.to_owned())
}

#[cfg(feature = "synthetic-launch")]
pub(crate) fn invented(code: Option<i32>, stdout: &[u8], stderr: &[u8]) -> Account {
    if !stderr.is_empty() {
        return Account::Unknown;
    }
    match (code, stdout) {
        (Some(3), b"signed-out\n") => Account::SignedOut,
        (Some(0), _) => signed_in(stdout).unwrap_or(Account::Unknown),
        _ => Account::Unknown,
    }
}

#[cfg(feature = "synthetic-launch")]
fn signed_in(stdout: &[u8]) -> Option<Account> {
    let text = std::str::from_utf8(stdout).ok()?;
    let mut lines = text.strip_suffix('\n')?.split('\n');
    if lines.next()? != "signed-in" {
        return None;
    }
    let mut next = lines.next();
    let email = if let Some(text) = next.and_then(|line| line.strip_prefix("email=")) {
        next = lines.next();
        Some(email(text)?)
    } else {
        None
    };
    let plan = if let Some(text) = next.and_then(|line| line.strip_prefix("plan=")) {
        next = lines.next();
        Some(plan(text)?)
    } else {
        None
    };
    if next.is_some() {
        return None;
    }
    Some(Account::SignedIn { email, plan })
}

fn valid_email_part(value: &str, max: usize) -> bool {
    !value.is_empty()
        && value.len() <= max
        && value
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && byte != b'@')
}

#[cfg(test)]
mod unverified_tests {
    use super::*;

    #[test]
    fn stage29_claude_auth_status_takes_only_bounded_allowlisted_fields() {
        let address = ["user", "@", "example.test"].concat();
        let body = serde_json::json!({
            "loggedIn": true, "authMethod": "claude.ai", "email": address,
            "subscriptionType": "max", "orgName": "Never Shown", "token": "never-read"
        })
        .to_string();
        match claude_auth_status(Some(0), body.as_bytes(), b"") {
            Account::SignedIn { email, plan } => {
                assert_eq!(email.as_deref(), Some(address.as_str()));
                assert_eq!(plan.as_deref(), Some("max"));
            }
            _ => panic!("exit 0 with a valid body is signed in"),
        }
        for (code, body, expected) in [
            (Some(0), r#"{"loggedIn":false}"#, "signed_out"),
            (Some(1), r#"{"loggedIn":true,"email":"a@b"}"#, "signed_out"),
            (Some(2), r#"{"loggedIn":true,"email":"a@b"}"#, "unknown"),
            (None, "", "unknown"),
        ] {
            let state = match claude_auth_status(code, body.as_bytes(), b"") {
                Account::SignedOut => "signed_out",
                Account::Unknown => "unknown",
                _ => "other",
            };
            assert_eq!(state, expected, "{code:?} {body}");
        }
        // Text output, other shapes and out-of-bounds values keep the state, never the text.
        for body in [
            "Logged in as user".to_owned(),
            "[]".to_owned(),
            r#"{"email":"a@@b","subscriptionType":" max"}"#.to_owned(),
            format!(
                r#"{{"email":"{}@b","subscriptionType":"{}"}}"#,
                "a".repeat(65),
                "p".repeat(65)
            ),
            r#"{"email":"a b@c","subscriptionType":"\u001b[31m"}"#.to_owned(),
            r#"{"email":7,"subscriptionType":["max"]}"#.to_owned(),
        ] {
            assert!(
                matches!(
                    claude_auth_status(Some(0), body.as_bytes(), b""),
                    Account::SignedIn {
                        email: None,
                        plan: None
                    }
                ),
                "{body}"
            );
        }
    }
}

#[cfg(all(test, feature = "synthetic-launch"))]
mod tests {
    use super::*;

    #[test]
    fn stage14_parser_accepts_only_the_rows_known_results() {
        let email = ["user", "@", "example.com"].concat();
        let plan = ["Pl", "us"].concat();
        for (fields, expected_email, expected_plan) in [
            (
                format!("email={email}\nplan={plan}\n"),
                Some(email.as_str()),
                Some(plan.as_str()),
            ),
            (format!("email={email}\n"), Some(email.as_str()), None),
            (format!("plan={plan}\n"), None, Some(plan.as_str())),
            (String::new(), None, None),
        ] {
            let output = format!("signed-in\n{fields}");
            match invented(Some(0), output.as_bytes(), b"") {
                Account::SignedIn { email, plan } => {
                    assert_eq!(email.as_deref(), expected_email);
                    assert_eq!(plan.as_deref(), expected_plan);
                }
                _ => panic!("fixture should parse as signed in"),
            }
        }
        assert!(matches!(
            invented(Some(3), b"signed-out\n", b""),
            Account::SignedOut
        ));
    }

    #[test]
    fn stage14_parser_rejects_unrecognized_exit_stream_and_shape() {
        for (code, stdout, stderr) in [
            (None, b"signed-in\n".as_slice(), b"".as_slice()),
            (Some(3), b"signed-in\n", b""),
            (Some(0), b"signed-out\n", b""),
            (Some(0), b"signed-in\n", b"unexpected"),
            (Some(0), b"version=0.0.15\nsigned-in\n", b""),
            (Some(0), b"signed-in\nemail=a@b\nemail=x@y\n", b""),
            (Some(0), b"signed-in\nplan=Plus\nplan=Plus\n", b""),
            (Some(0), b"signed-in\nbackend=fixture\n", b""),
            (Some(0), b"signed-in\nplan=\xff\n", b""),
            (Some(0), b"signed-in\nplan=\x1b[31mPlus\n", b""),
            (Some(0), b"signed-in\nplan= Plus\n", b""),
            (Some(0), b"signed-in\nemail=a@@b\n", b""),
            (Some(0), b"signed-in\nemail=a b@c\n", b""),
            (Some(0), b"signed-in\nemail=@b\n", b""),
            (Some(0), b"signed-in\nplan=\n", b""),
            (Some(0), b"signed-in", b""),
        ] {
            assert!(matches!(invented(code, stdout, stderr), Account::Unknown));
        }
        for output in [
            format!("signed-in\nemail={}@b\n", "a".repeat(65)),
            format!("signed-in\nemail=a@{}\n", "b".repeat(254)),
            format!("signed-in\nplan={}\n", "p".repeat(65)),
        ] {
            assert!(matches!(
                invented(Some(0), output.as_bytes(), b""),
                Account::Unknown
            ));
        }
    }
}
