//! Statement normalization and parsing of Lean audit output.
//!
//! Port of the corresponding helpers in
//! `backend/mathmind/verification/lean_backend.py`. The `#check`/`#print axioms`
//! output is untrusted: only the sentinel-delimited segment is parsed and the
//! axiom line is matched against the exact fully-qualified theorem name.

/// Unicode notations rewritten to their ASCII core syntax before comparison.
const UNICODE_REPLACEMENTS: &[(&str, &str)] = &[
    ("∀", "forall "),
    ("→", " -> "),
    ("↔", " <-> "),
    ("∧", " /\\ "),
    ("∨", " \\/ "),
    ("¬", "Not "),
    ("≤", " <= "),
    ("≥", " >= "),
    ("≠", " != "),
    ("ℕ", "Nat"),
    ("ℤ", "Int"),
    ("ℝ", "Real"),
    ("×", " * "),
];

/// One segment of Lean text: code to normalize, or a literal kept verbatim.
enum TextSegment<'a> {
    Code(&'a str),
    Literal(&'a str),
}

/// Split Lean text into code and literal segments.
///
/// Literals are double-quoted strings (with backslash escapes), raw strings
/// (`r#"..."#`) and quoted identifiers (`«...»`). Normalization only rewrites
/// code segments, so whitespace inside a literal is never collapsed and
/// `"a  b"` can never compare equal to `"a b"`.
fn split_literals(text: &str) -> Vec<TextSegment<'_>> {
    let chars: Vec<char> = text.chars().collect();
    let offsets: Vec<usize> = text
        .char_indices()
        .map(|(offset, _)| offset)
        .chain(std::iter::once(text.len()))
        .collect();
    let mut segments = Vec::new();
    let mut code_start = 0;
    let mut i = 0;
    while i < chars.len() {
        let literal_end = if let Some(end) = crate::scanner::raw_string_end(&chars, i) {
            Some(end)
        } else {
            match chars[i] {
                '"' => {
                    let mut j = i + 1;
                    while j < chars.len() {
                        if chars[j] == '\\' {
                            j += 2;
                            continue;
                        }
                        if chars[j] == '"' {
                            j += 1;
                            break;
                        }
                        j += 1;
                    }
                    Some(j.min(chars.len()))
                }
                '«' => {
                    let mut j = i + 1;
                    while j < chars.len() && chars[j] != '»' {
                        j += 1;
                    }
                    Some((j + 1).min(chars.len()))
                }
                // Character literal (an escaped one, or exactly `'c'`); an
                // identifier prime such as `foo'` is not a literal.
                '\'' if chars.get(i + 1) == Some(&'\\') => {
                    let mut j = i + 2;
                    while j < chars.len() && chars[j] != '\'' {
                        j += 1;
                    }
                    Some((j + 1).min(chars.len()))
                }
                '\'' if chars.get(i + 2) == Some(&'\'') => Some(i + 3),
                _ => None,
            }
        };
        let Some(end) = literal_end else {
            i += 1;
            continue;
        };
        if code_start < i {
            segments.push(TextSegment::Code(&text[offsets[code_start]..offsets[i]]));
        }
        segments.push(TextSegment::Literal(&text[offsets[i]..offsets[end]]));
        i = end;
        code_start = end;
    }
    if code_start < chars.len() {
        segments.push(TextSegment::Code(&text[offsets[code_start]..]));
    }
    segments
}

/// Apply `replacements` to code only; literal contents stay verbatim.
fn replace_outside_literals(text: &str, replacements: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(text.len());
    for segment in split_literals(text) {
        match segment {
            TextSegment::Literal(literal) => out.push_str(literal),
            TextSegment::Code(code) => {
                let mut piece = code.to_owned();
                for (src, dst) in replacements {
                    piece = piece.replace(src, dst);
                }
                out.push_str(&piece);
            }
        }
    }
    out
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for segment in split_literals(text) {
        match segment {
            TextSegment::Literal(literal) => {
                if pending_space && !out.is_empty() {
                    out.push(' ');
                }
                pending_space = false;
                out.push_str(literal);
            }
            TextSegment::Code(code) => {
                for c in code.chars() {
                    if c.is_whitespace() {
                        pending_space = true;
                    } else {
                        if pending_space && !out.is_empty() {
                            out.push(' ');
                        }
                        pending_space = false;
                        out.push(c);
                    }
                }
            }
        }
    }
    out
}

/// Remove whitespace around `(`, `)`, `,` and `:` (regex `\s*([(),:])\s*`),
/// never touching literal contents.
fn tighten_punctuation(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending = String::new();
    let mut drop_pending = false;
    for segment in split_literals(text) {
        match segment {
            TextSegment::Literal(literal) => {
                if drop_pending {
                    pending.clear();
                    drop_pending = false;
                }
                out.push_str(&pending);
                pending.clear();
                out.push_str(literal);
            }
            TextSegment::Code(code) => {
                for c in code.chars() {
                    if c.is_whitespace() {
                        pending.push(c);
                        continue;
                    }
                    if drop_pending {
                        pending.clear();
                        drop_pending = false;
                    }
                    if matches!(c, '(' | ')' | ',' | ':') {
                        pending.clear();
                        out.push(c);
                        drop_pending = true;
                    } else {
                        out.push_str(&pending);
                        pending.clear();
                        out.push(c);
                    }
                }
            }
        }
    }
    if !drop_pending {
        out.push_str(&pending);
    }
    out
}

/// Normalize `\s*->\s*` to ` -> ` outside literals.
fn normalize_arrow(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for segment in split_literals(text) {
        match segment {
            TextSegment::Literal(literal) => out.push_str(literal),
            TextSegment::Code(mut rest) => {
                while let Some(pos) = rest.find("->") {
                    out.push_str(&rest[..pos]);
                    while out.ends_with(char::is_whitespace) {
                        out.pop();
                    }
                    out.push_str(" -> ");
                    rest = rest[pos + 2..].trim_start();
                }
                out.push_str(rest);
            }
        }
    }
    out
}

/// Space out `,` and `:` (as in `replace(',', ", ").replace(':', " : ")`)
/// outside literals.
fn space_out_punctuation(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for segment in split_literals(text) {
        match segment {
            TextSegment::Literal(literal) => out.push_str(literal),
            TextSegment::Code(code) => {
                for c in code.chars() {
                    match c {
                        ',' => out.push_str(", "),
                        ':' => out.push_str(" : "),
                        _ => out.push(c),
                    }
                }
            }
        }
    }
    out
}

/// Rewrite theorem-header style `(a b : Nat) : P` as `forall (a b : Nat), P`.
pub(crate) fn rewrite_binder_header(statement: &str) -> String {
    let s = statement.trim();
    if !s.starts_with(['(', '{', '[']) {
        return s.to_owned();
    }
    let mut depth = 0i32;
    for (idx, ch) in s.char_indices() {
        match ch {
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => depth = (depth - 1).max(0),
            ':' if depth == 0 => {
                let binders = s[..idx].trim();
                let body = s[idx + 1..].trim();
                if !binders.is_empty() && !body.is_empty() {
                    return format!("forall {binders}, {body}");
                }
                break;
            }
            _ => {}
        }
    }
    s.to_owned()
}

/// Normalize a Lean type signature for sound textual comparison.
///
/// Only code is normalized: string literals, raw strings and guillemet
/// identifiers are preserved verbatim so distinct literal contents can never
/// compare equal.
#[must_use]
pub fn normalize_lean_statement(statement: &str) -> String {
    let mut s = statement.trim().to_owned();
    s = replace_outside_literals(&s, UNICODE_REPLACEMENTS);
    s = rewrite_binder_header(&s);
    s = collapse_whitespace(&s);
    s = tighten_punctuation(&s);
    s = space_out_punctuation(&s);
    s = normalize_arrow(&s);
    collapse_whitespace(&s)
}

/// Location of a `:<line>:<col>: <severity>:` prefix match in a Lean output line.
struct LocationSeverity {
    severity: &'static str,
    end: usize,
}

/// Find the first `:\d+:\d+:\s*(error|warning|info):\s*` occurrence.
///
/// Mirrors the lazy `^.*?:` prefix of the Python regexes: candidate positions
/// are tried left to right, and the earliest one where the whole pattern
/// matches wins.
fn find_location_severity(line: &str) -> Option<LocationSeverity> {
    const SEVERITIES: &[&str] = &["error", "warning", "info"];
    for (idx, c) in line.char_indices() {
        if c != ':' {
            continue;
        }
        let rest = &line[idx + 1..];
        let Some(after_line) = consume_digits(rest) else {
            continue;
        };
        let Some(after_line) = after_line.strip_prefix(':') else {
            continue;
        };
        let Some(after_col) = consume_digits(after_line) else {
            continue;
        };
        let Some(after_col) = after_col.strip_prefix(':') else {
            continue;
        };
        let after_col = after_col.trim_start();
        for severity in SEVERITIES {
            if let Some(after) = after_col.strip_prefix(severity) {
                if let Some(tail) = after.strip_prefix(':') {
                    let tail = tail.trim_start();
                    let end = line.len() - tail.len();
                    return Some(LocationSeverity { severity, end });
                }
            }
        }
    }
    None
}

fn consume_digits(text: &str) -> Option<&str> {
    let end = text
        .char_indices()
        .find(|(_, c)| !c.is_ascii_digit())
        .map_or(text.len(), |(idx, _)| idx);
    if end == 0 { None } else { Some(&text[end..]) }
}

/// Text after the per-run audit sentinel, or `None` when it is absent.
///
/// Everything before the sentinel is printed by the submitted source (or by
/// the `#check`s of its declarations) and is never trusted.
#[must_use]
pub fn audit_output_tail(stdout: &str, marker: &str) -> Option<String> {
    let idx = stdout.find(marker)?;
    let Some(line_end_rel) = stdout[idx..].find('\n') else {
        return Some(String::new());
    };
    Some(stdout[idx + line_end_rel + 1..].to_owned())
}

/// Text strictly between the begin/end axiom sentinels, or `None`.
///
/// A `'t' depends on axioms` line printed by `#check @t` (or embedded in the
/// theorem type) is outside this segment and can never be mistaken for the real
/// audit line.
#[must_use]
pub fn axioms_output_segment(stdout: &str, begin_marker: &str, end_marker: &str) -> Option<String> {
    let lines: Vec<&str> = stdout.lines().collect();
    let mut begin: Option<usize> = None;
    for (index, line) in lines.iter().enumerate() {
        match begin {
            None => {
                if line.contains(begin_marker) {
                    begin = Some(index);
                }
            }
            Some(b) => {
                if line.contains(end_marker) {
                    if index <= b {
                        return None;
                    }
                    return Some(lines[b + 1..index].join("\n"));
                }
            }
        }
    }
    None
}

/// Extract the resolved flag and axiom list from `#print axioms` output.
///
/// Only the exact fully-qualified name is accepted (no short-name fallback) and
/// only the first whole-line match is used.
#[must_use]
pub fn parse_axioms_output(stdout: &str, theorem_name: &str) -> (bool, Vec<String>) {
    let prefix = format!("'{theorem_name}' ");
    for line in stdout.lines() {
        let trimmed = line.trim_start_matches([' ', '\t']);
        let Some(rest) = trimmed.strip_prefix(&prefix) else {
            continue;
        };
        let tail = rest.trim_end_matches([' ', '\t', '\r']);
        if tail == "does not depend on any axioms" {
            return (true, Vec::new());
        }
        let Some(after) = tail.strip_prefix("depends on axioms:") else {
            continue;
        };
        let after = after.trim_start();
        let Some(inner) = after.strip_prefix('[') else {
            continue;
        };
        let Some(close) = inner.find(']') else {
            continue;
        };
        if !inner[close + 1..]
            .chars()
            .all(|c| matches!(c, ' ' | '\t' | '\r'))
        {
            continue;
        }
        let axioms = inner[..close]
            .split(',')
            .map(str::trim)
            .filter(|item| !item.is_empty())
            // The audit prints options set `pp.universes true`, so
            // universe-polymorphic constants appear as e.g.
            // `Classical.choice.{u}` / `sorryAx.{u}`. Strip the trailing
            // `.{...}` annotation so exact-name comparisons against the
            // standard axiom set (and the `sorryAx` check) are sound.
            // Declared names cannot contain `.{`, and `axiom` declarations
            // are rejected by the scanner, so this cannot forge an axiom.
            .map(|item| match item.find(".{") {
                Some(idx) if item.ends_with('}') => &item[..idx],
                _ => item,
            })
            .map(ToOwned::to_owned)
            .collect();
        return (true, axioms);
    }
    (false, Vec::new())
}

/// Every elaborated type printed by `#check @<theorem_name>`, in order.
#[must_use]
pub fn parse_check_signatures(stdout: &str, theorem_name: &str) -> Vec<String> {
    let lines: Vec<&str> = stdout.lines().collect();
    let at_prefix = format!("@{theorem_name} :");
    let plain_prefix = format!("{theorem_name} :");
    let mut signatures = Vec::new();
    let mut idx = 0;
    while idx < lines.len() {
        let line = lines[idx];
        let cleaned = match find_location_severity(line) {
            Some(loc) if loc.severity == "info" => line[loc.end..].trim(),
            _ => line.trim(),
        };
        let prefix = if cleaned.starts_with(&at_prefix) {
            Some(&at_prefix)
        } else if cleaned.starts_with(&plain_prefix) {
            Some(&plain_prefix)
        } else {
            None
        };
        let Some(prefix) = prefix else {
            idx += 1;
            continue;
        };
        let mut parts = vec![cleaned[prefix.len()..].trim().to_owned()];
        let mut j = idx + 1;
        while j < lines.len() {
            let next = lines[j];
            if next.trim().is_empty()
                || find_location_severity(next).is_some()
                || next.starts_with('\'')
            {
                break;
            }
            if next.starts_with([' ', '\t']) {
                parts.push(next.trim().to_owned());
                j += 1;
            } else {
                break;
            }
        }
        signatures.push(
            parts
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
        );
        idx = j;
    }
    signatures
}

/// First elaborated type printed by `#check @<theorem_name>`.
#[must_use]
pub fn parse_check_signature(stdout: &str, theorem_name: &str) -> Option<String> {
    parse_check_signatures(stdout, theorem_name)
        .into_iter()
        .next()
}

/// Parse the first `#check`-printed term from an output block.
#[must_use]
pub fn parse_printed_term(stdout: &str) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for line in stdout.lines() {
        if find_location_severity(line).is_some() {
            if !parts.is_empty() {
                break;
            }
            continue;
        }
        if line.trim().is_empty() {
            if !parts.is_empty() {
                break;
            }
            continue;
        }
        if parts.is_empty() || line.starts_with([' ', '\t']) {
            parts.push(line.trim().to_owned());
        } else {
            break;
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" "))
    }
}

fn mentions_type_or_sort(printed: &str) -> bool {
    if printed.contains(": Type") {
        return true;
    }
    let mut start = 0;
    while let Some(pos) = printed[start..].find(": Sort") {
        let idx = start + pos;
        let after = idx + ": Sort".len();
        if printed[after..]
            .chars()
            .next()
            .is_none_or(char::is_whitespace)
        {
            return true;
        }
        start = after;
    }
    false
}

/// Extract the type printed for the expected statement from the clean check.
///
/// Returns `None` when the marker is absent, nothing was printed, or the
/// expected statement elaborated to a `Type`/`Sort` rather than a proposition.
#[must_use]
pub fn parse_expected_signature(stdout: &str, marker: &str) -> Option<String> {
    let tail = audit_output_tail(stdout, marker)?;
    let printed = parse_printed_term(&tail)?;
    let printed = if let Some(stripped) = printed.strip_suffix(": Prop") {
        stripped.trim_end().to_owned()
    } else if mentions_type_or_sort(&printed) {
        return None;
    } else {
        printed
    };
    if printed.is_empty() {
        None
    } else {
        Some(printed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_unicode_and_binder_headers() {
        let s1 = normalize_lean_statement("∀ (a b : ℕ), a + b = b + a");
        let s2 = normalize_lean_statement("(a b : Nat) : a + b = b + a");
        assert_eq!(s1, s2);
    }

    #[test]
    fn normalizes_punctuation_and_arrows() {
        assert_eq!(
            normalize_lean_statement("( a ,  b )  ->   c"),
            "(a, b) -> c"
        );
        assert_eq!(normalize_lean_statement("x:ℕ"), "x : Nat");
        assert_eq!(normalize_lean_statement("¬  p ∧ q"), "Not p /\\ q");
    }

    #[test]
    fn normalization_preserves_literal_contents() {
        // Double vs single spaces inside a string literal are significant.
        assert_ne!(
            normalize_lean_statement("P \"a  b\""),
            normalize_lean_statement("P \"a b\"")
        );
        assert_eq!(normalize_lean_statement("P  \"a  b\""), "P \"a  b\"");
        // Whitespace outside the literal is still normalized.
        assert_eq!(normalize_lean_statement("P   \"a  b\"   q"), "P \"a  b\" q");
        // Punctuation and arrows inside literals are untouched.
        assert_eq!(
            normalize_lean_statement("f \"(a ,  b)  ->  c\""),
            "f \"(a ,  b)  ->  c\""
        );
        // Guillemet identifiers keep their exact spelling.
        assert_eq!(
            normalize_lean_statement("«x  y»  =  «x  y»"),
            "«x  y» = «x  y»"
        );
        // Escaped quotes do not end the literal early.
        assert_eq!(normalize_lean_statement("\"a \\\" b\""), "\"a \\\" b\"");
        // A character literal holding a quote cannot open a bogus string.
        assert_ne!(
            normalize_lean_statement("f '\"' \"a  b\""),
            normalize_lean_statement("f '\"' \"a b\"")
        );
        assert_eq!(
            normalize_lean_statement("f ' '   \"a  b\""),
            "f ' ' \"a  b\""
        );
        // Raw strings are preserved verbatim too.
        assert_eq!(
            normalize_lean_statement("r#\"a  ->  b\"#"),
            "r#\"a  ->  b\"#"
        );
    }

    #[test]
    fn rewrite_binder_header_is_depth_aware() {
        assert_eq!(
            rewrite_binder_header("(f : (Nat → Nat)) : True"),
            "forall (f : (Nat → Nat)), True"
        );
        assert_eq!(rewrite_binder_header("Nat → Nat"), "Nat → Nat");
    }

    #[test]
    fn parses_exact_name_axiom_lines_only() {
        let stdout = "'t' does not depend on any axioms\n";
        assert_eq!(parse_axioms_output(stdout, "t"), (true, vec![]));

        let stdout = "'Foo.t' depends on axioms: [propext, Classical.choice, Quot.sound]\n";
        let (resolved, axioms) = parse_axioms_output(stdout, "Foo.t");
        assert!(resolved);
        assert_eq!(axioms, vec!["propext", "Classical.choice", "Quot.sound"]);

        // Short name must not match a fully-qualified audit line.
        let stdout = "'t' does not depend on any axioms\n";
        assert_eq!(parse_axioms_output(stdout, "Foo.t"), (false, vec![]));

        // No fallback to a later match.
        let stdout = "'t' depends on axioms: [sorryAx]\n't' does not depend on any axioms\n";
        let (resolved, axioms) = parse_axioms_output(stdout, "t");
        assert!(resolved);
        assert_eq!(axioms, vec!["sorryAx"]);

        // Universe annotations (`pp.universes true`) are stripped so the
        // standard-axiom allowlist and `sorryAx` detection stay exact.
        let stdout = "'t' depends on axioms: [propext, Classical.choice.{u}, Quot.sound.{u}]\n";
        let (resolved, axioms) = parse_axioms_output(stdout, "t");
        assert!(resolved);
        assert_eq!(axioms, vec!["propext", "Classical.choice", "Quot.sound"]);
        let stdout = "'t' depends on axioms: [sorryAx.{u}]\n";
        let (resolved, axioms) = parse_axioms_output(stdout, "t");
        assert!(resolved);
        assert_eq!(axioms, vec!["sorryAx"]);
    }

    #[test]
    fn axiom_segment_is_bounded_by_sentinels() {
        let stdout = "__begin__\n't' depends on axioms: [propext]\n__end__\n't' depends on axioms: [sorryAx]\n";
        assert_eq!(
            axioms_output_segment(stdout, "__begin__", "__end__"),
            Some("'t' depends on axioms: [propext]".to_owned())
        );
        assert_eq!(axioms_output_segment(stdout, "missing", "__end__"), None);
        assert_eq!(axioms_output_segment(stdout, "__begin__", "missing"), None);
        assert_eq!(
            axioms_output_segment("__end__\n__begin__\n", "__begin__", "__end__"),
            None
        );
    }

    #[test]
    fn audit_tail_starts_after_marker_line() {
        let stdout = "source output\n__marker__\n't' does not depend on any axioms\n";
        assert_eq!(
            audit_output_tail(stdout, "__marker__"),
            Some("'t' does not depend on any axioms\n".to_owned())
        );
        assert_eq!(audit_output_tail("no marker", "__marker__"), None);
        assert_eq!(
            audit_output_tail("__marker__", "__marker__"),
            Some(String::new())
        );
    }

    #[test]
    fn parses_check_signatures_in_order_with_continuations() {
        let stdout = "f.lean:7:0: info: @t : ∀ (a b : Nat),\n  @Eq Nat a b\nt.lean:9:0: info: t : Nat → Nat\n";
        let signatures = parse_check_signatures(stdout, "t");
        assert_eq!(signatures.len(), 2);
        assert_eq!(signatures[0], "∀ (a b : Nat), @Eq Nat a b");
        assert_eq!(signatures[1], "Nat → Nat");
        assert_eq!(parse_check_signature(stdout, "t").unwrap(), signatures[0]);
    }

    #[test]
    fn parses_signatures_without_location_prefix() {
        let stdout = "t : ∀ (a b : Nat),\n  @Eq Nat a b\n";
        let signatures = parse_check_signatures(stdout, "t");
        assert_eq!(signatures, vec!["∀ (a b : Nat), @Eq Nat a b"]);
    }

    #[test]
    fn parses_expected_signature_and_rejects_types() {
        let stdout = "__stmt__\n1 = 1 : Prop\n";
        assert_eq!(
            parse_expected_signature(stdout, "__stmt__"),
            Some("1 = 1".to_owned())
        );
        let stdout = "__stmt__\nNat : Type\n";
        assert_eq!(parse_expected_signature(stdout, "__stmt__"), None);
        let stdout = "__stmt__\nList Nat : Sort (u+1)\n";
        assert_eq!(parse_expected_signature(stdout, "__stmt__"), None);
        assert_eq!(parse_expected_signature("no marker", "__stmt__"), None);
    }

    #[test]
    fn parses_first_printed_term_only() {
        let block = "\n  ∀ (a b : Nat),\n    @Eq Nat a b\nnext term\n";
        assert_eq!(
            parse_printed_term(block),
            Some("∀ (a b : Nat), @Eq Nat a b".to_owned())
        );
        assert_eq!(parse_printed_term(""), None);
    }
}
