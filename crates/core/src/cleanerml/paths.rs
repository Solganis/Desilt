use super::{Platform, Why};

pub(super) fn translate(path: &str, platform: Platform) -> Result<String, Why> {
    if platform == Platform::Windows {
        if path
            .split(['/', '\\'])
            .any(|name| name.ends_with(char::is_whitespace))
        {
            return Err(Why::WindowsWhitespace);
        }
        return Ok(windows(path));
    }
    unix(path, platform).ok_or_else(|| Why::UnsupportedPath(path.to_owned()))
}

/// Resolve only the user paths Desilt knows, without interpreting shell or Winapp2 syntax.
fn unix(path: &str, platform: Platform) -> Option<String> {
    if path.contains(['\\', '%']) || path.contains("**") {
        return None;
    }
    let (prefix, rest) = path.split_once('/')?;
    let variable = match prefix {
        "~" => "Home",
        name => {
            let name = name.strip_prefix('$')?;
            let name = name
                .strip_prefix('{')
                .and_then(|n| n.strip_suffix('}'))
                .unwrap_or_else(|| name.strip_suffix('$').unwrap_or(name));
            match name {
                "HOME" => "Home",
                "XDG_CACHE_HOME" if platform == Platform::Linux => "Cache",
                "XDG_CONFIG_HOME" if platform == Platform::Linux => "Config",
                "XDG_DATA_HOME" if platform == Platform::Linux => "Data",
                _ => return None,
            }
        }
    };
    if rest.contains('$') {
        return None;
    }
    let mut parts = rest.split('/').filter(|name| !name.is_empty()).peekable();
    let first = parts.peek()?;
    if first.contains(['*', '?']) {
        return None;
    }
    let mut result = format!("%{variable}%");
    for name in parts {
        if matches!(name, "." | "..") {
            return None;
        }
        result.push('/');
        result.push_str(name);
    }
    if rest.ends_with('/') {
        result.push('/');
    }
    Some(result)
}

/// `~` at the start is the profile of the user, `$NAME` and `${NAME}` are `%NAME%`, the
/// separators are backslashes, one where several met. One at the end stays: it says directory.
pub(super) fn windows(path: &str) -> String {
    let path = path.replace('/', "\\");
    let path = match path.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('\\') => format!("%UserProfile%{rest}"),
        _ => path,
    };
    let mut spelled = String::with_capacity(path.len());
    let mut rest = path.as_str();
    while let Some((before, after)) = rest.split_once('$') {
        spelled.push_str(before);
        let braced = after
            .strip_prefix('{')
            .and_then(|inner| inner.split_once('}'));
        let is_of_a_name = |letter: char| letter.is_ascii_alphanumeric() || letter == '_';
        let (name, following) = braced.unwrap_or_else(|| {
            let end = after.find(|letter| !is_of_a_name(letter));
            after.split_at(end.unwrap_or(after.len()))
        });
        if name.is_empty() {
            spelled.push('$');
        } else {
            spelled.push('%');
            spelled.push_str(name);
            spelled.push('%');
        }
        rest = following;
    }
    spelled.push_str(rest);
    // Only a share may open with two separators.
    let leading = spelled.len() - spelled.trim_start_matches('\\').len();
    let parts: Vec<&str> = spelled
        .split('\\')
        .filter(|part| !part.is_empty())
        .collect();
    let ending = if spelled.ends_with('\\') && !parts.is_empty() {
        "\\"
    } else {
        ""
    };
    let opening = "\\".repeat(leading.min(2));
    format!("{opening}{}{ending}", parts.join("\\"))
}
