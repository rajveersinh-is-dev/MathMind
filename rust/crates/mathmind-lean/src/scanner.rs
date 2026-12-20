//! Stage-1 lexical audit of untrusted Lean source.
//!
//! Port of the comment/raw-string/guillemet-aware scanner in
//! `backend/mathmind/verification/lean_backend.py`. The submitted source is
//! masked (comments removed, literal contents blanked) and then searched for
//! execution-capable or unsound constructs, unauthorized imports and
//! parser/pretty-printer attribute registrations.

use std::collections::BTreeSet;

/// Axioms that the Lean kernel itself is allowed to depend on.
pub const ALLOWED_STANDARD_AXIOMS: &[&str] = &["propext", "Classical.choice", "Quot.sound"];

/// Import roots always accepted in submitted source.
pub const ALLOWED_IMPORT_ROOTS: &[&str] = &["Init", "Std", "MathMindLean"];

/// Mathlib module prefixes accepted when Mathlib is available in the workspace.
///
/// Only purely mathematical libraries are listed. `Mathlib.Tactic` and
/// everything metaprogramming-related stays blocked: it would let submitted
/// source install tactics, macros and elaborators. Each prefix is present in
/// the vendored Mathlib checkout (`lean_workspace/.lake/packages/mathlib`).
pub const ALLOWED_MATHLIB_MODULE_PREFIXES: &[&str] = &[
    "Mathlib.Data",
    "Mathlib.Algebra",
    "Mathlib.NumberTheory",
    "Mathlib.Logic",
    "Mathlib.Combinatorics",
    "Mathlib.LinearAlgebra",
    "Mathlib.Topology",
    "Mathlib.Order",
];

/// Execution-capable, metaprogramming and unsound declaration keywords.
pub const FORBIDDEN_KEYWORDS: &[&str] = &[
    "#eval",
    "#reduce",
    "#check",
    "#print",
    "#compile",
    "sorry",
    "sorryAx",
    "admit",
    "axiom",
    "constant",
    "unsafe",
    "unsafeCast",
    "lcProof",
    "set_option",
    "debug.skipKernelTC",
    "partial",
    "opaque",
    "native_decide",
    "bv_decide",
    "notation",
    "notation3",
    "infix",
    "infixl",
    "infixr",
    "prefix",
    "postfix",
    "macro",
    "macro_rules",
    "elab",
    "elab_rules",
    "syntax",
    "declare_syntax_cat",
    "local",
    "scoped",
    "run_cmd",
    "run_tac",
    "initialize",
    "builtin_initialize",
    // Initializers registered by attribute rather than by the `initialize`
    // command. `@[init]` compiles today (its initializer only runs in importing
    // modules), so the deny-list must not depend on that subtlety.
    "init",
    "builtin_init",
    "addDecl",
];

/// Fully-qualified identifiers that can bypass the kernel or the compiler.
pub const FORBIDDEN_DOTTED_IDENTIFIERS: &[&str] =
    &["Lean.ofReduceBool", "Lean.trustCompiler", "Lean.addDecl"];

/// Attributes accepted on submitted declarations (strict allowlist).
///
/// Only benign annotations that cannot install parsers, formatters,
/// parenthesizers, delaborators, macros, elaborators or tactics are listed.
/// Every attribute name found in an `@[...]` block or an `attribute [...]`
/// command is checked against this list; anything unknown - in particular any
/// metaprogramming attribute registered by an imported module - is rejected.
pub const ALLOWED_ATTRIBUTES: &[&str] = &[
    // Elaboration/definitional-status hints.
    "reducible",
    "irreducible",
    "semireducible",
    // Compiler hints (never consulted by the kernel).
    "inline",
    "noinline",
    // Congruence/elimination metadata used by the equation compiler.
    "match_pattern",
    "congr",
    "elab_as_elim",
    "induction_eliminator",
    "cases_eliminator",
    "recursor",
    // Extensionality and rewriting hints.
    "ext",
    "refl",
    "symm",
    "trans",
    "norm_cast",
    "push_cast",
    // Automation sets.
    "aesop",
    "grind",
    // Documentation/deprecation metadata.
    "deprecated",
    "doc",
    "builtin_doc",
    "inherit_doc",
    // Linter suppression (never changes elaborated terms).
    "nolint",
    // The simplification set.
    "simp",
];

/// Result of the Stage-1 scan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanResult {
    /// Whether a `sorry`/`sorryAx`/`admit` construct was found.
    pub has_sorry: bool,
    /// Every forbidden construct or unauthorized import, in detection order.
    pub forbidden: Vec<String>,
}

impl ScanResult {
    /// Whether the source passed the Stage-1 audit.
    #[must_use]
    pub fn is_clean(&self) -> bool {
        self.forbidden.is_empty()
    }
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '\''
}

fn is_word_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Whether `c` can be the *left* neighbour of a Lean keyword while still being
/// part of the same identifier.
///
/// Letters, `_` and primes continue an identifier (`xrun_cmd` is one
/// identifier), but a digit does not: Lean lexes `1run_cmd` as the numeral `1`
/// followed by the command `run_cmd`, so digits must not hide a keyword.
fn continues_ident_left(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '\''
}

/// Exclusive end of a raw string starting at `chars[i] == 'r'`, if any.
///
/// Lean raw strings are `r##...#"..."#...##` with matching hash counts; the `r`
/// must start a token rather than continue an identifier.
pub(crate) fn raw_string_end(chars: &[char], i: usize) -> Option<usize> {
    if chars.get(i) != Some(&'r') {
        return None;
    }
    if i > 0 && is_ident_char(chars[i - 1]) {
        return None;
    }
    let mut j = i + 1;
    let mut hashes = 0;
    while j < chars.len() && chars[j] == '#' {
        hashes += 1;
        j += 1;
    }
    if j >= chars.len() || chars[j] != '"' {
        return None;
    }
    let mut k = j + 1;
    while k < chars.len() {
        if chars[k] == '"' {
            let closed = (1..=hashes).all(|h| chars.get(k + h) == Some(&'#'));
            if closed {
                return Some(k + hashes + 1);
            }
        }
        k += 1;
    }
    // Unterminated raw string: consume the rest, matching the Python scanner.
    Some(chars.len())
}

/// Strip nested `/- ... -/` block comments and `-- ...` line comments.
///
/// Strings (plain and raw), character literals and quoted identifiers
/// (`«...»`) are respected: comment markers inside them never open or close a
/// comment.
#[must_use]
pub fn strip_lean_comments(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    let mut block_depth = 0usize;
    let mut in_string = false;
    let mut in_guillemet = false;

    while i < n {
        let ch = chars[i];
        let nxt = chars.get(i + 1).copied();

        if block_depth > 0 {
            if ch == '/' && nxt == Some('-') {
                block_depth += 1;
                i += 2;
                continue;
            }
            if ch == '-' && nxt == Some('/') {
                block_depth -= 1;
                i += 2;
                if block_depth == 0 {
                    out.push(' ');
                }
                continue;
            }
            if ch == '\n' {
                out.push('\n');
            }
            i += 1;
            continue;
        }

        if in_string {
            out.push(ch);
            if ch == '\\' && i + 1 < n {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if ch == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }

        if in_guillemet {
            out.push(ch);
            if ch == '»' {
                in_guillemet = false;
            }
            i += 1;
            continue;
        }

        if let Some(end) = raw_string_end(&chars, i) {
            out.extend(&chars[i..end]);
            i = end;
            continue;
        }

        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            '«' => {
                in_guillemet = true;
                out.push(ch);
            }
            '\'' => {
                // Character literal, but not an identifier prime such as `foo'`.
                if nxt == Some('\\') {
                    let mut j = i + 2;
                    while j < n && chars[j] != '\'' {
                        j += 1;
                    }
                    if j < n {
                        out.extend(&chars[i..=j]);
                        i = j + 1;
                        continue;
                    }
                } else if nxt.is_some() && i + 2 < n && chars[i + 2] == '\'' {
                    out.extend(&chars[i..i + 3]);
                    i += 3;
                    continue;
                }
                out.push(ch);
            }
            '/' if nxt == Some('-') => {
                block_depth = 1;
                i += 2;
                continue;
            }
            '-' if nxt == Some('-') => {
                while i < n && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            _ => out.push(ch),
        }
        i += 1;
    }
    out
}

/// Blank the contents of strings, raw strings and quoted identifiers.
///
/// Structure (quotes, newlines) is preserved so line-oriented checks still
/// work, while text inside literals can never trigger the deny-list.
#[must_use]
pub fn mask_lean_literals(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    let mut in_string = false;
    let mut in_guillemet = false;

    while i < n {
        let ch = chars[i];
        let nxt = chars.get(i + 1).copied();

        if in_string {
            if ch == '\\' && i + 1 < n {
                out.push_str("  ");
                i += 2;
                continue;
            }
            if ch == '"' {
                in_string = false;
                out.push(ch);
            } else {
                out.push(if ch == '\n' { '\n' } else { ' ' });
            }
            i += 1;
            continue;
        }

        if in_guillemet {
            if ch == '»' {
                in_guillemet = false;
                out.push(ch);
            } else {
                out.push(if ch == '\n' { '\n' } else { ' ' });
            }
            i += 1;
            continue;
        }

        if let Some(end) = raw_string_end(&chars, i) {
            for &c in &chars[i..end] {
                out.push(if c == '\n' { '\n' } else { ' ' });
            }
            i = end;
            continue;
        }

        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            '«' => {
                in_guillemet = true;
                out.push(ch);
            }
            '\'' => {
                if nxt == Some('\\') {
                    let mut j = i + 2;
                    while j < n && chars[j] != '\'' {
                        j += 1;
                    }
                    if j < n {
                        out.extend(std::iter::repeat_n(' ', j + 1 - i));
                        i = j + 1;
                        continue;
                    }
                } else if nxt.is_some() && i + 2 < n && chars[i + 2] == '\'' {
                    out.push_str("   ");
                    i += 3;
                    continue;
                }
                out.push(ch);
            }
            _ => out.push(ch),
        }
        i += 1;
    }
    out
}

/// Find a keyword with Lean-like token boundaries.
///
/// Left boundary: the preceding character must not continue an identifier
/// ([`continues_ident_left`]), so a digit before the keyword cannot hide it;
/// right boundary: not `[A-Za-z0-9_']`.
fn contains_keyword(haystack: &str, needle: &str) -> bool {
    let mut start = 0;
    while let Some(pos) = haystack.get(start..).and_then(|s| s.find(needle)) {
        let idx = start + pos;
        let before_ok = haystack[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !continues_ident_left(c));
        let after = idx + needle.len();
        let after_ok = haystack[after..]
            .chars()
            .next()
            .is_none_or(|c| !is_ident_char(c));
        if before_ok && after_ok {
            return true;
        }
        start = idx + 1;
        if start >= haystack.len() {
            break;
        }
    }
    false
}

/// Skip whitespace characters starting at `index`.
fn skip_whitespace(chars: &[char], mut index: usize) -> usize {
    while index < chars.len() && chars[index].is_whitespace() {
        index += 1;
    }
    index
}

/// Exclusive end of a whole-word occurrence of `word` at `index`, if any.
///
/// Left boundary: not `[A-Za-z0-9_]`; right boundary: not an identifier char
/// (so `native` does not match inside `native_decide`).
fn word_end_at(chars: &[char], index: usize, word: &str) -> Option<usize> {
    let word: Vec<char> = word.chars().collect();
    if chars.get(index..index + word.len()) != Some(word.as_slice()) {
        return None;
    }
    let before_ok = index == 0 || !is_word_char(chars[index - 1]);
    let end = index + word.len();
    let after_ok = chars.get(end).is_none_or(|c| !is_ident_char(*c));
    (before_ok && after_ok).then_some(end)
}

/// Whether `text` contains `first middle last` with arbitrary whitespace
/// between the tokens and identifier boundaries around the word tokens.
///
/// Used for constructs that only bypass the kernel in combination, such as
/// `decide +native` and `native := true`.
fn contains_token_sequence(text: &str, first: &str, middle: &str, last: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let middle: Vec<char> = middle.chars().collect();
    (0..chars.len()).any(|index| {
        let Some(after_first) = word_end_at(&chars, index, first) else {
            return false;
        };
        let middle_start = skip_whitespace(&chars, after_first);
        if chars.get(middle_start..middle_start + middle.len()) != Some(middle.as_slice()) {
            return false;
        }
        let last_start = skip_whitespace(&chars, middle_start + middle.len());
        word_end_at(&chars, last_start, last).is_some()
    })
}

/// Hash commands, tolerating arbitrary whitespace between `#` and the name.
///
/// This only labels the offending command for the rejection message: every
/// residual `#` is rejected by [`scan_forbidden_constructs_with_mathlib`]
/// regardless of what precedes it, so no left-boundary check is needed here
/// (and none may be applied - `1#eval` and `x#eval` are real Lean commands).
fn hash_command_tags(text: &str) -> Vec<String> {
    const COMMANDS: &[&str] = &["eval", "reduce", "check", "print", "compile"];
    let mut tags = Vec::new();
    for (idx, _) in text.match_indices('#') {
        let rest = &text[idx + 1..];
        let trimmed = rest.trim_start();
        for command in COMMANDS {
            if let Some(after) = trimmed.strip_prefix(command) {
                let after_ok = after.chars().next().is_none_or(|c| !is_ident_char(c));
                if after_ok {
                    tags.push(format!("#{command}"));
                }
                break;
            }
        }
    }
    tags
}

fn tokenize_word(content: &str) -> Vec<&str> {
    content
        .split(|c: char| !is_word_char(c))
        .filter(|token| !token.is_empty())
        .collect()
}

/// Index of the `]` matching the `[` at `open`, honoring nesting.
fn matching_bracket(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, c) in chars.iter().enumerate().skip(open) {
        match c {
            '[' => depth += 1,
            ']' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

/// Split an attribute block's content on top-level commas.
///
/// Nested `(...)`, `{...}` and `[...]` groups (attribute arguments such as
/// `@[aesop safe [constructors]]`) stay attached to their entry.
fn split_attribute_entries(content: &[char]) -> Vec<String> {
    let mut entries = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    for &c in content {
        match c {
            '(' | '{' | '[' => {
                depth += 1;
                current.push(c);
            }
            ')' | '}' | ']' => {
                depth = depth.saturating_sub(1);
                current.push(c);
            }
            ',' if depth == 0 => entries.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    entries.push(current);
    entries
}

/// Attribute names applied by every `@[...]` block and `attribute [...]`
/// command in `text`, in source order.
///
/// `text` must already be comment-stripped and literal-masked. Entry modifiers
/// (`local`, `scoped`, removal `-`) are skipped; the first remaining word is
/// the attribute name. An entry holding a quoted identifier (`«...»`, masked)
/// is reported as `quoted_name` so it can never slip through unnoticed.
fn applied_attribute_names(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut names = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let open = if chars[i] == '@' && chars.get(i + 1) == Some(&'[') {
            Some(i + 1)
        } else if word_end_at(&chars, i, "attribute").is_some() {
            let next = skip_whitespace(&chars, i + "attribute".len());
            (chars.get(next) == Some(&'[')).then_some(next)
        } else {
            None
        };
        let Some(open) = open else {
            i += 1;
            continue;
        };
        let (content, next) = match matching_bracket(&chars, open) {
            Some(close) => (&chars[open + 1..close], close + 1),
            // Unterminated block: audit the remainder rather than ignoring it.
            None => (&chars[open + 1..], chars.len()),
        };
        for entry in split_attribute_entries(content) {
            if entry.contains('«') {
                names.push("quoted_name".to_owned());
                continue;
            }
            let tokens = tokenize_word(&entry);
            if let Some(name) = tokens
                .iter()
                .find(|token| !matches!(**token, "local" | "scoped"))
            {
                names.push((*name).to_owned());
            }
        }
        i = next;
    }
    names
}

/// Collect every imported module name, across newlines, in source order.
///
/// Runs on comment-stripped but *unmasked* text so it can only over-approximate
/// the import set, never miss a real import.
#[must_use]
pub fn extract_import_modules(lean_source: &str) -> Vec<String> {
    let stripped = strip_lean_comments(lean_source);
    let flattened = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut modules = Vec::new();
    for (idx, _) in flattened.match_indices("import") {
        let before_ok = flattened[..idx]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '\'' | '.')));
        if !before_ok {
            continue;
        }
        let after = &flattened[idx + "import".len()..];
        if after
            .chars()
            .next()
            .is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | '\''))
        {
            continue; // `important` or similar: `import` is not a whole keyword
        }
        let rest = after.trim_start();
        let module: String = rest
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '\'' | '.'))
            .collect();
        let module = module.trim_end_matches('.').to_owned();
        let module = if module.is_empty() {
            "<unparseable>".to_owned()
        } else {
            module
        };
        if !modules.contains(&module) {
            modules.push(module);
        }
    }
    modules
}

/// Whether `module_name` is an accepted import for submitted source.
///
/// `Init`/`Std`/`MathMindLean` are always accepted. A small allowlist of purely
/// mathematical Mathlib modules is accepted only when Mathlib is really
/// available in the Lean workspace.
#[must_use]
pub fn is_allowed_import(module_name: &str, mathlib_available: bool) -> bool {
    if module_name == "<unparseable>" {
        return false;
    }
    let root = module_name.split('.').next().unwrap_or(module_name);
    if ALLOWED_IMPORT_ROOTS.contains(&root) {
        return true;
    }
    if root != "Mathlib" || !mathlib_available {
        return false;
    }
    ALLOWED_MATHLIB_MODULE_PREFIXES
        .iter()
        .any(|prefix| module_name == *prefix || module_name.starts_with(&format!("{prefix}.")))
}

/// Stage-1 scan using Mathlib availability probed from the environment.
#[must_use]
pub fn scan_forbidden_constructs(lean_source: &str) -> ScanResult {
    let mathlib_available = crate::verify::env_workspace_has_mathlib();
    scan_forbidden_constructs_with_mathlib(lean_source, mathlib_available)
}

/// Stage-1 scan with an explicit Mathlib-availability fact.
#[must_use]
pub fn scan_forbidden_constructs_with_mathlib(
    lean_source: &str,
    mathlib_available: bool,
) -> ScanResult {
    let masked = mask_lean_literals(&strip_lean_comments(lean_source));
    let mut forbidden: Vec<String> = Vec::new();

    // W22-L-01: every `#` that survives comment stripping and literal masking
    // introduces a Lean command (or an array-literal/operator token). The audit
    // itself appends the only hash commands this verifier needs, so submitted
    // source has no legitimate use for one - and rejecting the raw character
    // closes `#eval`, `#reduce`, `#check`, `#print` and `#compile` regardless of
    // token adjacency (`1#eval`, `x#eval`, `# eval`). Array literals `#[...]`
    // are rejected as well: conservative by design.
    if masked.contains('#') && !forbidden.iter().any(|f| f == "#") {
        forbidden.push("#".to_owned());
    }

    for keyword in FORBIDDEN_KEYWORDS {
        if contains_keyword(&masked, keyword) && !forbidden.iter().any(|f| f == keyword) {
            forbidden.push((*keyword).to_owned());
        }
    }

    for tag in hash_command_tags(&masked) {
        if !forbidden.contains(&tag) {
            forbidden.push(tag);
        }
    }

    // Native-code evaluation flags that bypass kernel checking even when the
    // `native_decide` keyword itself is absent.
    for (first, middle, last, tag) in [
        ("decide", "+", "native", "decide +native"),
        ("native", ":=", "true", "native := true"),
    ] {
        if contains_token_sequence(&masked, first, middle, last)
            && !forbidden.iter().any(|f| f == tag)
        {
            forbidden.push(tag.to_owned());
        }
    }

    for dotted in FORBIDDEN_DOTTED_IDENTIFIERS {
        if masked.contains(dotted) && !forbidden.iter().any(|f| f == dotted) {
            forbidden.push((*dotted).to_owned());
        }
    }

    for name in applied_attribute_names(&masked) {
        if !ALLOWED_ATTRIBUTES.contains(&name.as_str()) {
            let tag = format!("attribute:{name}");
            if !forbidden.contains(&tag) {
                forbidden.push(tag);
            }
        }
    }

    for module_name in extract_import_modules(lean_source) {
        if !is_allowed_import(&module_name, mathlib_available) {
            let tag = format!("unauthorized_import:{module_name}");
            if !forbidden.contains(&tag) {
                forbidden.push(tag);
            }
        }
    }

    let has_sorry = forbidden
        .iter()
        .any(|f| matches!(f.as_str(), "sorry" | "sorryAx" | "admit"));
    ScanResult {
        has_sorry,
        forbidden,
    }
}

/// Whether `name` is a strict ASCII Lean identifier.
fn is_strict_lean_name(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    name.split('.').all(|segment| {
        let mut chars = segment.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        (first.is_ascii_alphabetic() || first == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '\''))
    })
}

/// Validate a caller-supplied theorem name before it is interpolated into
/// generated Lean source.
///
/// Rejects blank names, the anonymous `example` pseudo-name and anything that
/// is not a strict dotted Lean identifier (max 512 bytes). A leading
/// `_root_.` qualifier is stripped and the normalized name is returned.
pub fn validate_theorem_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(
            "Mandatory non-empty theorem_name is required (anonymous 'example' is rejected)."
                .to_owned(),
        );
    }
    if trimmed == "example" {
        return Err(
            "Mandatory non-empty theorem_name is required (anonymous 'example' is rejected)."
                .to_owned(),
        );
    }
    let name = trimmed.strip_prefix("_root_.").unwrap_or(trimmed);
    if name.len() > 512 || !is_strict_lean_name(name) {
        return Err(
            "Invalid theorem_name: expected a strict Lean identifier (letters, digits, '_', primes and '.' separators)."
                .to_owned(),
        );
    }
    Ok(name.to_owned())
}

/// Token pattern used for declaration discovery: `[A-Za-z_][A-Za-z0-9_'.]*`.
fn lean_tokens(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    for (idx, c) in text.char_indices() {
        match start {
            None => {
                if c.is_ascii_alphabetic() || c == '_' {
                    start = Some(idx);
                }
            }
            Some(s) => {
                if !(c.is_ascii_alphanumeric() || matches!(c, '_' | '\'' | '.')) {
                    tokens.push(&text[s..idx]);
                    start = None;
                }
            }
        }
    }
    if let Some(s) = start {
        tokens.push(&text[s..]);
    }
    tokens
}

/// Collect fully-qualified `theorem`/`lemma`/`def`/`abbrev` names declared by
/// `lean_source`, tracking `namespace`/`section`/`mutual`/`end` scoping.
///
/// This is a fast pre-check only; the Lean provenance probe is authoritative.
#[must_use]
pub fn declared_names(lean_source: &str) -> BTreeSet<String> {
    const DECLARATION_KEYWORDS: &[&str] = &["theorem", "lemma", "def", "abbrev"];

    let text = mask_lean_literals(&strip_lean_comments(lean_source));
    let tokens = lean_tokens(&text);
    let mut declared = BTreeSet::new();
    let mut prefix: Vec<String> = Vec::new();
    let mut scopes: Vec<&str> = Vec::new();

    let qualify = |name: &str, prefix: &[String]| -> String {
        if let Some(rooted) = name.strip_prefix("_root_.") {
            return rooted.to_owned();
        }
        if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{}.{}", prefix.join("."), name)
        }
    };

    let mut i = 0;
    while i < tokens.len() {
        let tok = tokens[i];
        if tok == "namespace" && i + 1 < tokens.len() {
            let mut ns_name = tokens[i + 1];
            if let Some(rooted) = ns_name.strip_prefix("_root_.") {
                prefix.clear();
                ns_name = rooted;
            }
            scopes.push("namespace");
            prefix.push(ns_name.to_owned());
            i += 2;
            continue;
        }
        if tok == "section" || tok == "mutual" {
            scopes.push(if tok == "section" {
                "section"
            } else {
                "mutual"
            });
            i += 1;
            continue;
        }
        if tok == "end" {
            if let Some(scope) = scopes.pop() {
                if scope == "namespace" {
                    prefix.pop();
                }
            }
            i += 1;
            continue;
        }
        if DECLARATION_KEYWORDS.contains(&tok) && i + 1 < tokens.len() {
            let name_tok = tokens[i + 1];
            if is_strict_lean_name(name_tok) {
                declared.insert(qualify(name_tok, &prefix));
            }
            i += 1;
            continue;
        }
        i += 1;
    }
    declared
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_comments_handles_nesting_line_comments_and_strings() {
        let src = "-- sorry in line comment\n\
                   def msg : String := \"sorry inside string\"\n\
                   /- outer comment /- nested sorry -/ still inside comment axiom foo -/\n\
                   theorem ok (n : Nat) : n = n := rfl\n";
        let stripped = strip_lean_comments(src);
        assert!(!stripped.contains("axiom foo"));
        assert!(!stripped.contains("nested sorry"));
        assert!(stripped.contains("\"sorry inside string\""));
        assert!(stripped.contains("theorem ok"));
    }

    #[test]
    fn raw_strings_and_guillemets_are_not_scanned() {
        let src = "def a := r#\"sorry axiom #eval\"#\n\
                   def «weird sorry» := 1\n\
                   def b := \"#print axioms\"\n\
                   theorem ok : True := trivial\n";
        let result = scan_forbidden_constructs_with_mathlib(src, false);
        assert!(result.forbidden.is_empty(), "{:?}", result.forbidden);
        assert!(!result.has_sorry);
    }

    #[test]
    fn detects_every_bypass_construct() {
        let cases: &[(&str, &str)] = &[
            ("sorry", "theorem t : 1 = 1 := by sorry"),
            ("admit", "theorem t : 1 = 1 := by admit"),
            (
                "axiom",
                "axiom fake_ax : 1 = 2\ntheorem t : 1 = 2 := fake_ax",
            ),
            (
                "unsafe",
                "unsafe def f : Nat := 0\ntheorem t : 1 = 1 := rfl",
            ),
            (
                "partial",
                "partial def loop : Nat := loop\ntheorem t : 1 = 1 := rfl",
            ),
            ("opaque", "opaque x : Nat\ntheorem t : 1 = 1 := rfl"),
            ("native_decide", "theorem t : 1 + 1 = 2 := by native_decide"),
            (
                "Lean.ofReduceBool",
                "theorem t : True := by exact Lean.ofReduceBool true",
            ),
            (
                "Lean.trustCompiler",
                "theorem t : True := by exact Lean.trustCompiler",
            ),
            (
                "unauthorized_import:Mathlib.Tactic",
                "import Mathlib.Tactic\ntheorem t : 1 = 1 := rfl",
            ),
            ("#eval", "#eval 1 + 1\ntheorem t : 1 = 1 := rfl"),
            ("#print", "# print axioms Nat.add\ntheorem t : 1 = 1 := rfl"),
            (
                "set_option",
                "set_option maxHeartbeats 0 in\ntheorem t : 1 = 1 := rfl",
            ),
            (
                "debug.skipKernelTC",
                "set_option debug.skipKernelTC true\ntheorem t : 1 = 1 := rfl",
            ),
            (
                "attribute:app_unexpander",
                "@[app_unexpander foo] def bar : Nat := 0",
            ),
            ("attribute:delab", "@[delab foo] def bar : Nat := 0"),
            ("attribute:pp_foo", "@[pp_foo] def bar : Nat := 0"),
            (
                "attribute:command_elab",
                "@[command_elab foo] def bar : Nat := 0",
            ),
            ("attribute:term_parser", "@[term_parser] def bar : Nat := 0"),
            ("attribute:formatter", "@[formatter foo] def bar : Nat := 0"),
            (
                "attribute:parenthesizer",
                "@[parenthesizer foo] def bar : Nat := 0",
            ),
            (
                "attribute:category_parenthesizer",
                "@[category_parenthesizer foo] def bar : Nat := 0",
            ),
            (
                "attribute:combinator_formatter",
                "@[combinator_formatter foo] def bar : Nat := 0",
            ),
            ("bv_decide", "theorem t : 1 + 1 = 2 := by bv_decide"),
            (
                "decide +native",
                "theorem t : 1 + 1 = 2 := by decide +native",
            ),
            (
                "decide +native",
                "theorem t : 1 + 1 = 2 := by decide  +  native",
            ),
            (
                "native := true",
                "def opts := (native := true)\ntheorem t : 1 = 1 := rfl",
            ),
        ];
        for (expected, snippet) in cases {
            let result = scan_forbidden_constructs_with_mathlib(snippet, true);
            assert!(
                result.forbidden.iter().any(|f| f == expected),
                "expected {expected} in {:?} for {snippet}",
                result.forbidden
            );
            if matches!(*expected, "sorry" | "admit") {
                assert!(result.has_sorry, "{expected} should set has_sorry");
            }
        }
    }

    #[test]
    fn rejects_residual_hash_and_adjacent_hash_commands() {
        // W22-L-01: `#` directly after a word character is still a Lean command
        // (`1#eval` and `x#eval` execute), and every hash command is rejected
        // regardless of adjacency or spacing.
        for (expected, snippet) in [
            (
                "#",
                "def x := 1#eval IO.println \"ran\"\ntheorem t : True := trivial",
            ),
            (
                "#",
                "def x := 1\ndef y := x#eval IO.println \"ran\"\ntheorem t : True := trivial",
            ),
            ("#reduce", "#reduce 1 + 1\ntheorem t : True := trivial"),
            ("#check", "#check Nat\ntheorem t : True := trivial"),
            (
                "#print",
                "#print axioms Nat.add\ntheorem t : True := trivial",
            ),
            ("#compile", "#compile 1\ntheorem t : True := trivial"),
            ("#eval", "# eval 1\ntheorem t : True := trivial"),
            // Consequence of rejecting every raw `#`: array literals too.
            (
                "#",
                "def a : Array Nat := #[1, 2]\ntheorem t : True := trivial",
            ),
        ] {
            let result = scan_forbidden_constructs_with_mathlib(snippet, false);
            assert!(
                result.forbidden.iter().any(|f| f == expected),
                "expected {expected} in {:?} for {snippet}",
                result.forbidden
            );
        }
    }

    #[test]
    fn rejects_command_keywords_without_adjacency_bypasses() {
        // W22-L-01/W22-L-05: prefixed and digit-adjacent forms must be caught,
        // and prefixed attribute forms must be rejected by the allowlist.
        for (expected, snippet) in [
            (
                "run_cmd",
                "def x := 1run_cmd pure ()\ntheorem t : True := trivial",
            ),
            ("run_cmd", "run_cmd pure ()\ntheorem t : True := trivial"),
            (
                "run_tac",
                "def x := 1run_tac skip\ntheorem t : True := trivial",
            ),
            (
                "elab",
                "elab \"foo\" : term => pure (mkSorry [] false)\ntheorem t : True := trivial",
            ),
            (
                "macro",
                "macro \"foo\" : term => `(True)\ntheorem t : True := trivial",
            ),
            ("initialize", "initialize evil : IO Unit := pure ()"),
            (
                "builtin_initialize",
                "builtin_initialize evil : IO Unit := pure ()",
            ),
            ("init", "@[init] def evilInit : IO Unit := pure ()"),
            ("builtin_init", "builtin_init evil : IO Unit := pure ()"),
            ("init", "init evil : IO Unit := pure ()"),
            (
                "attribute:builtin_term_elab",
                "@[builtin_term_elab] def evil : Nat := 0",
            ),
            (
                "attribute:builtin_command_elab",
                "@[builtin_command_elab] def evil : Nat := 0",
            ),
            ("attribute:init", "@[init] def evil : Nat := 0"),
        ] {
            let result = scan_forbidden_constructs_with_mathlib(snippet, false);
            assert!(
                result.forbidden.iter().any(|f| f == expected),
                "expected {expected} in {:?} for {snippet}",
                result.forbidden
            );
        }
    }

    #[test]
    fn plain_identifiers_containing_denied_substrings_are_allowed() {
        let src = "def initial : Nat := 0\n\
                   def xrun_cmd : Nat := 0\n\
                   def initialize_count : Nat := 0\n\
                   theorem init_lemma : True := trivial\n\
                   theorem t : True := trivial\n";
        let result = scan_forbidden_constructs_with_mathlib(src, false);
        assert!(result.forbidden.is_empty(), "{:?}", result.forbidden);
    }

    #[test]
    fn allowed_attributes_pass_and_unknown_attributes_are_rejected() {
        for attribute in ALLOWED_ATTRIBUTES {
            let src =
                format!("@[{attribute}] def decorated : Nat := 0\ntheorem t : True := trivial\n");
            let result = scan_forbidden_constructs_with_mathlib(&src, false);
            assert!(
                result.forbidden.is_empty(),
                "allowed attribute {attribute} rejected: {:?}",
                result.forbidden
            );
        }

        // Unknown attributes are rejected even when no deny-list mentions them.
        for (expected, src) in [
            ("attribute:pp_evil", "@[pp_evil] def d : Nat := 0"),
            ("attribute:delab", "@[delab] def d : Nat := 0"),
            ("attribute:my_macro", "@[my_macro] def d : Nat := 0"),
            ("attribute:to_additive", "@[to_additive] def d : Nat := 0"),
            ("attribute:quoted_name", "@[«simp»] def d : Nat := 0"),
            ("attribute:pp_evil", "attribute [pp_evil] Nat.add"),
            ("attribute:pp_evil", "@[simp, pp_evil] def d : Nat := 0"),
        ] {
            let result = scan_forbidden_constructs_with_mathlib(src, false);
            assert!(
                result.forbidden.iter().any(|f| f == expected),
                "expected {expected} in {:?} for {src}",
                result.forbidden
            );
        }

        // Bracketed lemma lists are not attribute applications.
        let lemma_list = scan_forbidden_constructs_with_mathlib(
            "theorem t (n : Nat) : n = n := by simp [Nat.add_comm]",
            false,
        );
        assert!(
            lemma_list.forbidden.is_empty(),
            "{:?}",
            lemma_list.forbidden
        );

        // Attribute arguments may contain nested bracket groups...
        let nested = scan_forbidden_constructs_with_mathlib(
            "@[aesop safe [constructors]] def d : Nat := 0",
            false,
        );
        assert!(nested.forbidden.is_empty(), "{:?}", nested.forbidden);

        // ...and a dangerous attribute after such a group is still found.
        let hidden = scan_forbidden_constructs_with_mathlib(
            "@[aesop safe [constructors], pp_evil] def d : Nat := 0",
            false,
        );
        assert!(
            hidden.forbidden.iter().any(|f| f == "attribute:pp_evil"),
            "{:?}",
            hidden.forbidden
        );
    }

    #[test]
    fn safe_imports_and_comment_only_sorry_are_allowed() {
        let src = "import Init.Data.Nat.Basic\n\
                   /- /- sorry -/ safe nested comment -/\n\
                   -- admit in line comment\n\
                   theorem safe_thm (n : Nat) : n + 0 = n := Nat.add_zero n\n";
        let result = scan_forbidden_constructs_with_mathlib(src, false);
        assert!(!result.has_sorry);
        assert!(result.forbidden.is_empty(), "{:?}", result.forbidden);
    }

    #[test]
    fn mathlib_allowlist_requires_availability() {
        let blocked = scan_forbidden_constructs_with_mathlib(
            "import Mathlib.Data.Nat.Basic\ntheorem t : 1 = 1 := rfl",
            false,
        );
        assert!(
            blocked
                .forbidden
                .iter()
                .any(|f| f == "unauthorized_import:Mathlib.Data.Nat.Basic")
        );
        let allowed = scan_forbidden_constructs_with_mathlib(
            "import Mathlib.Data.Nat.Basic\ntheorem t : 1 = 1 := rfl",
            true,
        );
        assert!(allowed.forbidden.is_empty(), "{:?}", allowed.forbidden);
        assert!(is_allowed_import("Mathlib.Data.Nat.Basic", true));
        assert!(is_allowed_import("Mathlib.Algebra.Group.Defs", true));
        assert!(is_allowed_import("Mathlib.NumberTheory.Primes", true));
        assert!(is_allowed_import("Mathlib.Logic.Basic", true));
        assert!(is_allowed_import("Mathlib.Data", true));
        // Purely mathematical prefixes added for Wave 25; each exists in the
        // vendored Mathlib checkout.
        for prefix in [
            "Mathlib.Combinatorics",
            "Mathlib.LinearAlgebra",
            "Mathlib.Topology",
            "Mathlib.Order",
        ] {
            assert!(is_allowed_import(prefix, true), "{prefix} must be allowed");
            assert!(
                is_allowed_import(&format!("{prefix}.Basic"), true),
                "{prefix}.Basic must be allowed"
            );
            assert!(
                !is_allowed_import(prefix, false),
                "{prefix} must require Mathlib availability"
            );
        }
        assert!(!is_allowed_import("Mathlib.Data.Nat.Basic", false));
        assert!(!is_allowed_import("Mathlib.Tactic", true));
        assert!(!is_allowed_import("Mathlib", true));
        assert!(!is_allowed_import("Mathlib.Meta.Foo", true));
        assert!(is_allowed_import("Init.Prelude", false));
        assert!(is_allowed_import("Std.Tactic.Basic", false));
        assert!(is_allowed_import("MathMindLean.Basic", false));
        assert!(!is_allowed_import("Evil.Module", false));
    }

    #[test]
    fn detects_active_sorry_after_nested_comment() {
        let src = "/- /- inner -/ -/\ntheorem sneak : 1 = 2 := by sorry\n";
        let result = scan_forbidden_constructs_with_mathlib(src, false);
        assert!(result.has_sorry);
        assert!(result.forbidden.iter().any(|f| f == "sorry"));
    }

    #[test]
    fn keyword_boundaries_respect_identifiers() {
        let src = "theorem notation_ok : True := trivial\n\
                   def locals : Nat := 0\n\
                   theorem t : True := trivial\n";
        let result = scan_forbidden_constructs_with_mathlib(src, false);
        assert!(result.forbidden.is_empty(), "{:?}", result.forbidden);
    }

    #[test]
    fn extracts_imports_across_newlines() {
        let src = "import Init.Data.Nat.Basic\nimport\n  Mathlib.Data.Nat.Basic\n\
                   /- import Evil.X -/\nimport MathMindLean\n";
        assert_eq!(
            extract_import_modules(src),
            vec![
                "Init.Data.Nat.Basic",
                "Mathlib.Data.Nat.Basic",
                "MathMindLean"
            ]
        );
    }

    #[test]
    fn validates_theorem_names_strictly() {
        assert_eq!(validate_theorem_name(" Foo.bar' ").unwrap(), "Foo.bar'");
        assert_eq!(
            validate_theorem_name("_root_.Nat.add_comm").unwrap(),
            "Nat.add_comm"
        );
        assert!(validate_theorem_name("").is_err());
        assert!(validate_theorem_name("example").is_err());
        assert!(validate_theorem_name("  example ").is_err());
        assert!(validate_theorem_name("t\n#eval 1").is_err());
        assert!(validate_theorem_name("t #eval").is_err());
        assert!(validate_theorem_name("1abc").is_err());
        assert!(validate_theorem_name("a..b").is_err());
        assert!(validate_theorem_name(&"a".repeat(513)).is_err());
        assert!(validate_theorem_name(&"a".repeat(512)).is_ok());
    }

    #[test]
    fn declared_names_track_namespaces_and_scopes() {
        let src = "namespace Foo\n\
                   section\n\
                   theorem bar : True := trivial\n\
                   end\n\
                   namespace Baz\n\
                   lemma qux : True := trivial\n\
                   end Baz\n\
                   def plain : Nat := 0\n\
                   end Foo\n\
                   theorem rooted : True := trivial\n";
        let names = declared_names(src);
        for expected in ["Foo.bar", "Foo.Baz.qux", "Foo.plain", "rooted"] {
            assert!(names.contains(expected), "missing {expected}: {names:?}");
        }
        assert!(!names.contains("bar"));
    }
}
