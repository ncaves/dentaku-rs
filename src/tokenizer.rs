//! Port of `Dentaku::Tokenizer` and `Dentaku::TokenScanner`: same scanners,
//! same order, same regular expressions (case-insensitive), same conditions.

use std::sync::OnceLock;

use fancy_regex::Regex;
use indexmap::IndexMap;

use crate::error::{Error, Result, TokenizerReason};
use crate::value::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OperatorTok {
    Pow,
    Add,
    Subtract,
    Multiply,
    Divide,
    Mod,
    BitOr,
    BitAnd,
    BitShiftLeft,
    BitShiftRight,
    Negate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ComparatorTok {
    Le,
    Ge,
    Ne,
    Lt,
    Gt,
    Eq,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CombinatorTok {
    And,
    Or,
    Xor,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GroupingTok {
    Open,
    Close,
    Comma,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaseTok {
    Open,
    Close,
    Then,
    When,
    Else,
}

#[derive(Clone, Debug)]
pub(crate) enum Token {
    Whitespace,
    Null,
    DateTime(Value),
    Numeric(Value),
    Str(String),
    Operator(OperatorTok),
    Grouping(GroupingTok),
    ArrayStart,
    ArrayEnd,
    LBracket,
    RBracket,
    MemberAccess(String),
    Case(CaseTok),
    Comparator(ComparatorTok),
    Combinator(CombinatorTok),
    Logical(bool),
    Function(String),
    Identifier(String),
}

impl Token {
    /// `token.value == :close` (a grouping `)` or a case `END`)
    pub(crate) fn has_close_value(&self) -> bool {
        matches!(
            self,
            Token::Grouping(GroupingTok::Close) | Token::Case(CaseTok::Close)
        )
    }
}

pub(crate) struct TokenizeOptions<'a> {
    pub aliases: &'a IndexMap<String, Vec<String>>,
    pub raw_date_literals: bool,
    /// dentaku 3.5 scanners
    pub v35: bool,
}

macro_rules! scanner_regex {
    ($name:ident, $pat:literal) => {
        fn $name() -> &'static Regex {
            static R: OnceLock<Regex> = OnceLock::new();
            R.get_or_init(|| {
                Regex::new(concat!("(?i)^(?:", $pat, ")")).expect("valid scanner regex")
            })
        }
    };
}

// Ruby's \s is ASCII whitespace.
scanner_regex!(re_whitespace, r"[ \t\r\n\f\v]+");
scanner_regex!(re_null, r"null\b");
scanner_regex!(
    re_datetime,
    r"[0-9]{2}(?:[0-9]{2})?-[0-9]{1,2}-[0-9]{1,2}(?:[ |T][0-9]{1,2}:[0-9]{1,2}:[0-9]{1,2}(?:\.[0-9]*)?)? ?(?:Z|(?:[+\-][0-9]{2}:?[0-9]{2}))?(?![0-9])"
);
scanner_regex!(
    re_numeric,
    r"(?:[0-9]+(?:\.[0-9]+)?|\.[0-9]+)(?:[eE][+\-]?[0-9]+)?\b"
);
scanner_regex!(re_hexadecimal, r"0x[0-9a-f]+\b");
scanner_regex!(re_double_quoted, r#""[^"]*""#);
scanner_regex!(re_single_quoted, r"'[^']*'");
scanner_regex!(re_negate, r"-");
// 3.5: no `xor`, and the scanner has no condition
scanner_regex!(re_combinator_v35, r"(?:and|or|&&|\|\|)[ \t\r\n\f\v]");
scanner_regex!(re_combinator, r"(?:and|or|xor|&&|\|\|)[ \t\r\n\f\v]");
scanner_regex!(re_operator, r"\^|\+|-|\*|/|%|\||&|<<|>>");
scanner_regex!(re_grouping, r"\(|\)|,");
scanner_regex!(re_array, r"\{|\}|,");
scanner_regex!(re_access, r"\[|\]");
scanner_regex!(re_member_access, r"\.[\p{Alphabetic}_]\w*");
scanner_regex!(re_case, r"(?:case|end|then|when|else)\b");
scanner_regex!(re_comparator, r"<=|>=|!=|<>|<|>|==|=");
scanner_regex!(re_boolean, r"(?:true|false)\b");
// Ruby's \w is ASCII-only (unlike [[:word:]] and \b, which are Unicode)
scanner_regex!(re_function, r"[A-Za-z0-9_]+!?[ \t\r\n\f\v]*\(");
scanner_regex!(re_identifier, r"[\w.]+\b");
scanner_regex!(re_quoted_identifier, r"`[^`]*`");

fn comment_regex() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    R.get_or_init(|| Regex::new(r"/\*[^*]*\*+(?:[^*/][^*]*\*+)*/").expect("valid regex"))
}

fn find<'t>(re: &Regex, s: &'t str) -> Option<&'t str> {
    match re.find(s) {
        Ok(Some(m)) if m.start() == 0 => Some(m.as_str()),
        _ => None,
    }
}

/// Scanners ending in `\b` (Unicode word boundary) cannot use the regex
/// crate's DFA and would re-scan the whole remaining input on every token.
/// Their matches only contain word characters, dots and (numbers) an exponent
/// sign, so running them on that run plus the next character (the one `\b`
/// looks at) gives the same result in time proportional to the token.
fn word_window(s: &str, exponent_sign: bool) -> &str {
    let mut prev = None;
    let mut end = s.len();
    for (i, c) in s.char_indices() {
        let ok = c.is_alphanumeric()
            || c == '_'
            || c == '.'
            || !c.is_ascii()
            || (exponent_sign && (c == '+' || c == '-') && matches!(prev, Some('e') | Some('E')));
        if !ok {
            end = i;
            break;
        }
        prev = Some(c);
    }
    let next = s[end..].chars().next().map_or(0, char::len_utf8);
    &s[..end + next]
}

fn find_word<'t>(re: &Regex, s: &'t str, exponent_sign: bool) -> Option<&'t str> {
    find(re, word_window(s, exponent_sign))
}

/// At most `max` bytes of `s` (on a char boundary). Scanners with look-around
/// run on fancy-regex's backtracking engine, which would otherwise retry the
/// anchored pattern at every position of the remaining input; their matches
/// are short, so a small window is equivalent and keeps tokenizing linear.
fn window(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn is_ruby_space(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\n' | '\x0B' | '\x0C')
}

/// `not(?=\s)(?!\s*\()|!(?!=)` (case-insensitive), without regex backtracking.
fn logical_not_len(rest: &str) -> Option<usize> {
    if let Some(after) = rest.strip_prefix('!') {
        return if after.starts_with('=') {
            None
        } else {
            Some(1)
        };
    }
    let head = rest.get(..3)?;
    if !head.eq_ignore_ascii_case("not") {
        return None;
    }
    let after = &rest[3..];
    if !after.starts_with(is_ruby_space) {
        return None;
    }
    if after.trim_start_matches(is_ruby_space).starts_with('(') {
        return None;
    }
    Some(3)
}

/// `operand_expected?(last_token)`: `-` is a negation and `not` a prefix operator.
fn operand_expected(last: Option<&Token>) -> bool {
    match last {
        None => true,
        Some(Token::Operator(_)) | Some(Token::Comparator(_)) | Some(Token::Combinator(_)) => true,
        Some(Token::Case(c)) => *c != CaseTok::Close,
        Some(Token::Grouping(GroupingTok::Open)) | Some(Token::Grouping(GroupingTok::Comma)) => {
            true
        }
        Some(Token::LBracket) | Some(Token::ArrayStart) => true,
        _ => false,
    }
}

/// dentaku 3.5's negate condition
fn negate_expected_v35(last: Option<&Token>) -> bool {
    matches!(
        last,
        None | Some(Token::Operator(_))
            | Some(Token::Comparator(_))
            | Some(Token::Combinator(_))
            | Some(Token::Grouping(GroupingTok::Open))
            | Some(Token::Grouping(GroupingTok::Comma))
    )
}

fn strip_quotes(raw: &str, q: char) -> String {
    let s = raw.strip_prefix(q).unwrap_or(raw);
    s.strip_suffix(q).unwrap_or(s).to_string()
}

/// Tries every scanner in order; returns the consumed length and the tokens.
fn scan(
    rest: &str,
    last: Option<&Token>,
    raw_date_literals: bool,
    v35: bool,
) -> Result<Option<(usize, Vec<Token>)>> {
    if let Some(m) = find_word(re_null(), rest, false) {
        return Ok(Some((m.len(), vec![Token::Null])));
    }
    if let Some(m) = find(re_whitespace(), rest) {
        return Ok(Some((m.len(), vec![Token::Whitespace])));
    }
    if raw_date_literals {
        if let Some(m) = find(re_datetime(), window(rest, 64)) {
            let dt = crate::datetime::parse_time(m)?;
            return Ok(Some((m.len(), vec![Token::DateTime(Value::DateTime(dt))])));
        }
    }
    if let Some(m) = find_word(re_numeric(), rest, true) {
        if let Some(v) = crate::num::parse_numeric_string(m) {
            return Ok(Some((m.len(), vec![Token::Numeric(v)])));
        }
    }
    if let Some(m) = find_word(re_hexadecimal(), rest, false) {
        if let Some(v) = crate::num::parse_hexadecimal_string(m) {
            return Ok(Some((m.len(), vec![Token::Numeric(v)])));
        }
    }
    if let Some(m) = find(re_double_quoted(), rest) {
        return Ok(Some((m.len(), vec![Token::Str(strip_quotes(m, '"'))])));
    }
    if let Some(m) = find(re_single_quoted(), rest) {
        return Ok(Some((m.len(), vec![Token::Str(strip_quotes(m, '\''))])));
    }
    let negate_ok = if v35 {
        negate_expected_v35(last)
    } else {
        operand_expected(last)
    };
    if negate_ok {
        if let Some(m) = find(re_negate(), rest) {
            return Ok(Some((m.len(), vec![Token::Operator(OperatorTok::Negate)])));
        }
    }
    let combinator = if v35 {
        find(re_combinator_v35(), rest)
    } else if !operand_expected(last) {
        find(re_combinator(), rest)
    } else {
        None
    };
    {
        if let Some(m) = combinator {
            let tok = match m.trim().to_lowercase().as_str() {
                "and" | "&&" => CombinatorTok::And,
                "or" | "||" => CombinatorTok::Or,
                _ => CombinatorTok::Xor,
            };
            return Ok(Some((m.len(), vec![Token::Combinator(tok)])));
        }
    }
    if !v35 && operand_expected(last) {
        if let Some(len) = logical_not_len(rest) {
            return Ok(Some((len, vec![Token::Combinator(CombinatorTok::Not)])));
        }
    }
    if let Some(m) = find(re_operator(), rest) {
        let op = match m {
            "^" => OperatorTok::Pow,
            "+" => OperatorTok::Add,
            "-" => OperatorTok::Subtract,
            "*" => OperatorTok::Multiply,
            "/" => OperatorTok::Divide,
            "%" => OperatorTok::Mod,
            "|" => OperatorTok::BitOr,
            "&" => OperatorTok::BitAnd,
            "<<" => OperatorTok::BitShiftLeft,
            _ => OperatorTok::BitShiftRight,
        };
        return Ok(Some((m.len(), vec![Token::Operator(op)])));
    }
    if let Some(m) = find(re_grouping(), rest) {
        let g = match m {
            "(" => GroupingTok::Open,
            ")" => GroupingTok::Close,
            _ => GroupingTok::Comma,
        };
        return Ok(Some((m.len(), vec![Token::Grouping(g)])));
    }
    if let Some(m) = find(re_array(), rest) {
        // ',' is always taken by the grouping scanner first
        let t = if m == "{" {
            Token::ArrayStart
        } else {
            Token::ArrayEnd
        };
        return Ok(Some((m.len(), vec![t])));
    }
    if let Some(m) = find(re_access(), rest) {
        let t = if m == "[" {
            Token::LBracket
        } else {
            Token::RBracket
        };
        return Ok(Some((m.len(), vec![t])));
    }
    let member_ok = matches!(
        last,
        Some(Token::MemberAccess(_))
            | Some(Token::RBracket)
            | Some(Token::Grouping(GroupingTok::Close))
    );
    if member_ok && !v35 {
        if let Some(m) = find(re_member_access(), rest) {
            return Ok(Some((
                m.len(),
                vec![Token::MemberAccess(m[1..].to_string())],
            )));
        }
    }
    if let Some(m) = find_word(re_case(), rest, false) {
        let c = match m.to_lowercase().as_str() {
            "case" => CaseTok::Open,
            "end" => CaseTok::Close,
            "then" => CaseTok::Then,
            "when" => CaseTok::When,
            _ => CaseTok::Else,
        };
        return Ok(Some((m.len(), vec![Token::Case(c)])));
    }
    if let Some(m) = find(re_comparator(), rest) {
        let c = match m {
            "<=" => ComparatorTok::Le,
            ">=" => ComparatorTok::Ge,
            "!=" | "<>" => ComparatorTok::Ne,
            "<" => ComparatorTok::Lt,
            ">" => ComparatorTok::Gt,
            _ => ComparatorTok::Eq,
        };
        return Ok(Some((m.len(), vec![Token::Comparator(c)])));
    }
    if let Some(m) = find_word(re_boolean(), rest, false) {
        return Ok(Some((
            m.len(),
            vec![Token::Logical(m.trim().eq_ignore_ascii_case("true"))],
        )));
    }
    if let Some(m) = find(re_function(), rest) {
        let name = m.replace('(', "").trim().to_lowercase();
        return Ok(Some((
            m.len(),
            vec![Token::Function(name), Token::Grouping(GroupingTok::Open)],
        )));
    }
    if let Some(m) = find_word(re_identifier(), rest, false) {
        return Ok(Some((
            m.len(),
            vec![Token::Identifier(m.trim().to_string())],
        )));
    }
    if let Some(m) = find(re_quoted_identifier(), rest) {
        return Ok(Some((
            m.len(),
            vec![Token::Identifier(strip_quotes(m, '`'))],
        )));
    }
    Ok(None)
}

pub(crate) fn tokenize(input: &str, options: &TokenizeOptions<'_>) -> Result<Vec<Token>> {
    let stripped = strip_comments(input);
    let replaced = replace_aliases(&stripped, options.aliases, options.v35);
    let mut rest: &str = &replaced;
    let mut tokens: Vec<Token> = Vec::new();
    let mut nesting: i64 = 0;
    let mut after_whitespace = false;

    while !rest.is_empty() {
        let scanned = scan(rest, tokens.last(), options.raw_date_literals, options.v35)?;
        let (len, new_tokens) = match scanned {
            Some(s) => s,
            None => return Err(parse_error(rest)),
        };
        if len == 0 {
            return Err(Error::tokenizer(
                TokenizerReason::UnexpectedZeroWidthMatch,
                format!("unexpected zero-width match at '{}'", rest),
            ));
        }
        for token in new_tokens {
            match token {
                Token::Grouping(GroupingTok::Open) => nesting += 1,
                Token::Grouping(GroupingTok::Close) => nesting -= 1,
                _ => {}
            }
            if nesting < 0 {
                return Err(Error::tokenizer(
                    TokenizerReason::TooManyClosingParentheses,
                    "too many closing parentheses",
                ));
            }
            if matches!(token, Token::MemberAccess(_)) && after_whitespace {
                return Err(parse_error(rest));
            }
            after_whitespace = matches!(token, Token::Whitespace);
            if !after_whitespace {
                tokens.push(token);
            }
        }
        rest = &rest[len..];
    }

    if nesting > 0 {
        return Err(Error::tokenizer(
            TokenizerReason::TooManyOpeningParentheses,
            "too many opening parentheses",
        ));
    }
    Ok(tokens)
}

fn parse_error(at: &str) -> Error {
    Error::tokenizer(
        TokenizerReason::ParseError,
        format!("parse error at: '{}'", at),
    )
}

fn strip_comments(input: &str) -> String {
    let re = comment_regex();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    while pos < input.len() {
        match re.find_from_pos(input, pos) {
            Ok(Some(m)) if m.end() > m.start() => {
                out.push_str(&input[pos..m.start()]);
                pos = m.end();
            }
            _ => break,
        }
    }
    out.push_str(&input[pos..]);
    out
}

fn regex_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn is_punct(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_punctuation();
    }
    static R: OnceLock<Regex> = OnceLock::new();
    let re = R.get_or_init(|| Regex::new(r"^\p{P}$").expect("valid regex"));
    re.is_match(c.encode_utf8(&mut [0u8; 4])).unwrap_or(false)
}

/// `Tokenizer#replace_aliases`: `alias(` is rewritten to `canonical(`.
fn replace_aliases(input: &str, aliases: &IndexMap<String, Vec<String>>, v35: bool) -> String {
    let values: Vec<String> = aliases
        .values()
        .flatten()
        .map(|v| regex_escape(v))
        .collect();
    if values.is_empty() {
        return input.to_string();
    }
    // 3.5 requires the `(` right after the alias
    let lookahead = if v35 { r"(?=\()" } else { r"(?=\s*\()" };
    let re = match Regex::new(&format!(r"(?i)({}){}", values.join("|"), lookahead)) {
        Ok(r) => r,
        Err(_) => return input.to_string(),
    };
    let mut out = String::with_capacity(input.len());
    let mut copied = 0;
    let mut pos = 0;
    while pos <= input.len() {
        let m = match re.find_from_pos(input, pos) {
            Ok(Some(m)) => m,
            _ => break,
        };
        let start = m.start();
        let preceded_ok = start == 0
            || input[..start]
                .chars()
                .next_back()
                .map_or(true, |c| is_punct(c) || c.is_whitespace());
        if preceded_ok {
            let matched = m.as_str();
            let canonical = aliases
                .iter()
                .find(|(_, list)| {
                    list.iter()
                        .any(|a| a.to_lowercase() == matched.to_lowercase())
                })
                .map(|(k, _)| k.clone());
            if let Some(name) = canonical {
                out.push_str(&input[copied..start]);
                out.push_str(&name);
                copied = m.end();
            }
            pos = m.end().max(start + 1);
        } else {
            pos = start + input[start..].chars().next().map_or(1, |c| c.len_utf8());
        }
    }
    out.push_str(&input[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(s: &str) -> Vec<Token> {
        let aliases = IndexMap::new();
        tokenize(
            s,
            &TokenizeOptions {
                aliases: &aliases,
                raw_date_literals: true,
                v35: false,
            },
        )
        .unwrap()
    }

    #[test]
    fn negation_and_subtraction() {
        let t = toks("1 - - 2");
        assert!(matches!(t[1], Token::Operator(OperatorTok::Subtract)));
        assert!(matches!(t[2], Token::Operator(OperatorTok::Negate)));
    }

    #[test]
    fn functions_and_identifiers() {
        let t = toks("round (x.y, 2)");
        assert!(matches!(&t[0], Token::Function(n) if n == "round"));
        assert!(matches!(&t[2], Token::Identifier(n) if n == "x.y"));
    }

    #[test]
    fn combinators_need_whitespace() {
        let t = toks("a and b");
        assert!(matches!(t[1], Token::Combinator(CombinatorTok::And)));
        let t = toks("NOT(a)");
        assert!(matches!(&t[0], Token::Function(n) if n == "not"));
    }

    #[test]
    fn aliases() {
        let mut aliases = IndexMap::new();
        aliases.insert("round".to_string(), vec!["redondear".to_string()]);
        let t = tokenize(
            "REDONDEAR(1.5)",
            &TokenizeOptions {
                aliases: &aliases,
                raw_date_literals: true,
                v35: false,
            },
        )
        .unwrap();
        assert!(matches!(&t[0], Token::Function(n) if n == "round"));
    }

    #[test]
    fn long_formulas_tokenize_in_linear_time() {
        let f = (0..5000)
            .map(|i| format!("concepto_{}", i))
            .collect::<Vec<_>>()
            .join(" + ");
        let t = std::time::Instant::now();
        assert_eq!(toks(&f).len(), 9999);
        assert!(t.elapsed().as_secs_f64() < 2.0, "took {:?}", t.elapsed());
    }

    #[test]
    fn unicode_identifiers_like_ruby() {
        assert!(matches!(&toks("ñandú + 1")[0], Token::Identifier(n) if n == "ñandú"));
        assert!(matches!(&toks("5ñ")[0], Token::Identifier(n) if n == "5ñ"));
        assert!(matches!(&toks("1.5km")[1], Token::Identifier(n) if n == ".5km"));
        // \w is ASCII in Ruby: `días(` is not a function call
        assert!(matches!(&toks("días(1)")[0], Token::Identifier(n) if n == "días"));
    }
}
