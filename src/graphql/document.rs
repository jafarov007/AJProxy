//! The language of GraphQL, as far as it is needed to tell what a text asks for.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    Name,
    /// With its `$`.
    Variable,
    Number,
    /// With its quotes.
    Text,
    Sign,
    Comment,
    /// Also commas, which mean nothing.
    Space,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Token<'a> {
    pub kind: TokenKind,
    pub text: &'a str,
    /// Where it starts.
    pub at: usize,
}

/// All of the text in pieces, also what is no GraphQL.
pub fn tokens(text: &str) -> impl Iterator<Item = Token<'_>> {
    let mut at = 0;
    std::iter::from_fn(move || {
        let rest = &text[at..];
        let (kind, len) = first(rest)?;
        let token = Token {
            kind,
            text: &rest[..len],
            at,
        };
        at += len;
        Some(token)
    })
}

fn first(rest: &str) -> Option<(TokenKind, usize)> {
    let c = rest.chars().next()?;
    let is_space = |c: char| c.is_whitespace() || c == ',' || c == '\u{feff}';
    let is_name = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let until = |fits: &dyn Fn(char) -> bool| rest.find(|c| !fits(c)).unwrap_or(rest.len());
    let starts_number = |text: &str| text.starts_with(|c: char| c.is_ascii_digit());
    Some(match c {
        _ if is_space(c) => (TokenKind::Space, until(&is_space)),
        '#' => {
            let is_inside = |c| c != '\n' && c != '\r';
            (TokenKind::Comment, until(&is_inside))
        }
        '"' => (TokenKind::Text, text_end(rest)),
        '$' => {
            let len = rest[1..].find(|c| !is_name(c)).unwrap_or(rest.len() - 1);
            let is_alone = len == 0;
            let kind = if is_alone {
                TokenKind::Sign
            } else {
                TokenKind::Variable
            };
            (kind, len + 1)
        }
        _ if starts_number(rest) || (c == '-' && starts_number(&rest[1..])) => {
            let is_part = |c: char| c.is_ascii_alphanumeric() || "+-.".contains(c);
            (TokenKind::Number, until(&is_part))
        }
        _ if is_name(c) => (TokenKind::Name, until(&is_name)),
        '.' if rest.starts_with("...") => (TokenKind::Sign, 3),
        c => (TokenKind::Sign, c.len_utf8()),
    })
}

fn text_end(rest: &str) -> usize {
    if let Some(inside) = rest.strip_prefix("\"\"\"") {
        let mut from = 0;
        while let Some(end) = inside[from..].find("\"\"\"") {
            let end = from + end;
            if !inside[..end].ends_with('\\') {
                return end + 6;
            }
            from = end + 3;
        }
        return rest.len();
    }
    let mut is_escaped = false;
    for (at, c) in rest.char_indices().skip(1) {
        match c {
            '\n' | '\r' => return at,
            _ if is_escaped => is_escaped = false,
            '\\' => is_escaped = true,
            '"' => return at + 1,
            _ => {}
        }
    }
    rest.len()
}

/// Without space and comments.
pub fn meaning(text: &str) -> Vec<Token<'_>> {
    let is_kept = |token: &Token| !matches!(token.kind, TokenKind::Space | TokenKind::Comment);
    tokens(text).filter(is_kept).collect()
}

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    Hash,
    PartialOrd,
    Ord,
    serde::Serialize,
    serde::Deserialize,
)]
pub enum Kind {
    #[default]
    Query,
    Mutation,
    Subscription,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Self::Query => "query",
            Self::Mutation => "mutation",
            Self::Subscription => "subscription",
        }
    }

    fn of(word: &str) -> Option<Self> {
        let kinds = [Self::Query, Self::Mutation, Self::Subscription];
        kinds.into_iter().find(|kind| kind.word() == word)
    }
}

/// One of the things that a text can ask for.
#[derive(Clone, Debug, PartialEq)]
pub struct Definition {
    pub kind: Kind,
    pub name: String,
    /// What it asks for first, by the names of the schema.
    pub fields: Vec<String>,
}

/// What stands between the outermost braces.
#[derive(Default)]
struct Selection {
    fields: Vec<String>,
    spreads: Vec<String>,
}

/// `None` if this is not a whole GraphQL text that asks for something.
pub fn read(text: &str) -> Option<Vec<Definition>> {
    let tokens = meaning(text);
    let mut found: Vec<(Kind, String, Selection)> = vec![];
    let mut fragments: HashMap<String, Selection> = HashMap::new();
    let mut at = 0;
    while let Some(token) = tokens.get(at) {
        if token.text == "{" {
            let (selection, end) = select(&tokens, at)?;
            found.push((Kind::Query, String::new(), selection));
            at = end;
            continue;
        }
        let kind = Kind::of(token.text);
        if kind.is_none() && token.text != "fragment" {
            return None;
        }
        let name = tokens
            .get(at + 1)
            .filter(|token| token.kind == TokenKind::Name)
            .map_or(String::new(), |token| token.text.to_string());
        // The variables can have braces, too, in their defaults.
        let mut depth = 0;
        let start = tokens[at..].iter().position(|token| {
            match token.text {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => {}
            }
            token.text == "{" && depth == 0
        })?;
        let (selection, end) = select(&tokens, at + start)?;
        match kind {
            Some(kind) => found.push((kind, name, selection)),
            None => drop(fragments.insert(name, selection)),
        }
        at = end;
    }
    let definitions = found.into_iter().map(|(kind, name, selection)| {
        let mut fields = selection.fields;
        let mut open = selection.spreads;
        // Fragments may name each other, also in a circle.
        let mut known = HashSet::new();
        while let Some(name) = open.pop() {
            let Some(fragment) = fragments.get(&name) else {
                continue;
            };
            if known.insert(name) {
                fields.extend(fragment.fields.iter().cloned());
                open.extend(fragment.spreads.iter().cloned());
            }
        }
        let mut seen = HashSet::new();
        fields.retain(|field| seen.insert(field.clone()));
        Definition { kind, name, fields }
    });
    let definitions: Vec<_> = definitions.collect();
    (!definitions.is_empty()).then_some(definitions)
}

/// Reads from the brace at `at` to the one that closes it, and returns the
/// position after that.
fn select(tokens: &[Token], at: usize) -> Option<(Selection, usize)> {
    let mut found = Selection::default();
    // For every open brace whether its fields belong to the outermost ones.
    let mut braces: Vec<bool> = vec![];
    // Arguments can have braces, too.
    let mut arguments = 0;
    let mut is_inline = true;
    let mut i = at;
    while let Some(token) = tokens.get(i) {
        let next = tokens.get(i + 1);
        i += 1;
        match token.text {
            "(" => arguments += 1,
            ")" if arguments == 0 => return None,
            ")" => arguments -= 1,
            _ if arguments > 0 => {}
            "{" => {
                let is_outer = braces.last().copied().unwrap_or(true) && is_inline;
                braces.push(is_outer);
                is_inline = false;
            }
            "}" => {
                braces.pop();
                is_inline = false;
                if braces.is_empty() {
                    return Some((found, i));
                }
            }
            // The name of a directive.
            "@" => i += 1,
            "..." => {
                let name = next.filter(|next| next.kind == TokenKind::Name);
                is_inline = name.is_none_or(|name| name.text == "on");
                match name {
                    Some(name) if !is_inline => {
                        if braces.last() == Some(&true) {
                            found.spreads.push(name.text.to_string());
                        }
                        i += 1;
                    }
                    // The word and the type.
                    Some(_) => i += 2,
                    None => {}
                }
            }
            _ if token.kind == TokenKind::Name => {
                is_inline = false;
                let is_alias = next.is_some_and(|next| next.text == ":");
                if is_alias {
                    // What follows is what the schema calls it.
                    i += 1;
                } else if braces.last() == Some(&true) {
                    found.fields.push(token.text.to_string());
                }
            }
            _ => return None,
        }
    }
    None
}

/// A value that is written in the text, instead of coming as a variable.
#[derive(Debug, PartialEq)]
pub struct Literal<'a> {
    pub name: &'a str,
    /// Without the quotes.
    pub at: Range<usize>,
}

/// The values of all arguments, but not the defaults of variables and what is
/// said to directives.
pub fn literals(text: &str) -> Vec<Literal<'_>> {
    let tokens = meaning(text);
    let mut found = vec![];
    let mut braces = 0;
    // Open parentheses and what is inside of them, and whether it counts.
    let mut inside = 0;
    let mut counts = false;
    let mut name = "";
    for (i, token) in tokens.iter().enumerate() {
        let next = tokens.get(i + 1).map_or("", |next| next.text);
        match token.text {
            "(" if inside == 0 => {
                inside = 1;
                let is_directive = i >= 2 && tokens[i - 2].text == "@";
                counts = braces > 0 && !is_directive;
            }
            "(" | "[" | "{" if inside > 0 => inside += 1,
            ")" | "]" | "}" if inside > 0 => inside -= 1,
            "{" => braces += 1,
            "}" => braces -= 1,
            _ if inside == 0 || !counts => {}
            _ if token.kind == TokenKind::Name && next == ":" => name = token.text,
            text if matches!(
                token.kind,
                TokenKind::Name | TokenKind::Number | TokenKind::Text
            ) =>
            {
                let quotes = match text {
                    _ if token.kind != TokenKind::Text => 0,
                    text if text.len() >= 6 && text.starts_with("\"\"\"") => 3,
                    text if text.len() >= 2 => 1,
                    _ => continue,
                };
                let at = token.at + quotes..token.at + text.len() - quotes;
                found.push(Literal { name, at });
            }
            _ => {}
        }
    }
    found
}

/// Spreads a text on one line over several ones. `None` if there is nothing
/// to do. Only the space between the parts changes.
pub fn indent(text: &str) -> Option<String> {
    if text.trim().contains('\n') || text.len() < 40 {
        return None;
    }
    read(text)?;
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0;
    // Open parentheses and brackets, and braces within them.
    let mut inside = 0;
    let mut last = Token {
        kind: TokenKind::Space,
        text: "",
        at: 0,
    };
    let mut before_last = "";
    let mut had_comma = false;
    let line = |out: &mut String, depth: usize| {
        if !out.is_empty() {
            out.push('\n');
        }
        out.extend(std::iter::repeat_n("  ", depth));
    };
    for token in tokens(text) {
        match token.kind {
            TokenKind::Comment => return None,
            TokenKind::Space => {
                had_comma |= token.text.contains(',');
                continue;
            }
            _ => {}
        }
        let is_value = |token: &Token| token.kind != TokenKind::Sign;
        let closes = |text: &str| matches!(text, ")" | "]" | "}");
        let opens = |text: &str| matches!(text, "(" | "[" | "{");
        if inside > 0 {
            let is_next = is_value(&last) || closes(last.text) || last.text == "!";
            let is_new = is_value(&token) || opens(token.text);
            if had_comma && !closes(token.text) {
                out.push_str(", ");
            } else if matches!(last.text, ":" | "=" | "|")
                || matches!(token.text, "=" | "|" | "@")
                || (is_next && is_new)
            {
                out.push(' ');
            }
            match token.text {
                text if opens(text) => inside += 1,
                text if closes(text) => inside -= 1,
                _ => {}
            }
        } else {
            match token.text {
                "{" => {
                    if !out.is_empty() && !last.text.is_empty() {
                        match last.text {
                            "}" => line(&mut out, depth),
                            "{" => {}
                            _ => out.push(' '),
                        }
                    }
                    depth += 1;
                }
                "}" => {
                    depth = depth.saturating_sub(1);
                    line(&mut out, depth);
                }
                "(" | "[" => inside += 1,
                "@" => out.push(' '),
                ":" => {}
                _ if last.text == ":" => out.push(' '),
                _ if last.text == "@" => {}
                // `... on Type` and `...Name`
                "on" if last.text == "..." => out.push(' '),
                _ if last.text == "..." => {}
                _ if last.text == "on" && (before_last == "..." || depth == 0) => out.push(' '),
                _ if depth == 0 && !matches!(last.text, "" | "}") => out.push(' '),
                _ => line(&mut out, depth),
            }
        }
        out.push_str(token.text);
        had_comma = false;
        before_last = last.text;
        last = token;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LONG: &str = r#"query Orders($first: Int = 10, $by: Order = {field: "date", up: true}) @cached(ttl: 5) { mine: orders(first: $first, by: $by, tags: ["a", "b"]) @include(if: true) { id ...Line total(in: EUR) } ... on Query { me { id } } ...Rest } fragment Rest on Query { ...Rest health me { name } } fragment Line on Order { orders { sku } }"#;

    fn told(text: &str) -> Vec<(Kind, String, String)> {
        let read = read(text).unwrap_or_default().into_iter();
        read.map(|own| (own.kind, own.name, own.fields.join(" ")))
            .collect()
    }

    #[test]
    fn texts_say_what_they_ask_for() {
        let one = |kind, name: &str, fields: &str| (kind, name.to_string(), fields.to_string());
        assert_eq!(told(LONG), [one(Kind::Query, "Orders", "orders me health")]);
        assert_eq!(told("{ a b { c } }"), [one(Kind::Query, "", "a b")]);
        let two = "# first\nmutation A { a: pay(note: \"}{\") }\nsubscription { news }";
        assert_eq!(
            told(two),
            [
                one(Kind::Mutation, "A", "pay"),
                one(Kind::Subscription, "", "news")
            ]
        );
        let block = r#"{ say(text: """a "quoted" } \""" { """) }"#;
        assert_eq!(told(block), [one(Kind::Query, "", "say")]);
    }

    #[test]
    fn other_texts_are_no_graphql() {
        for text in [
            "",
            "query",
            "red shoes",
            "query shoes",
            "{",
            "{ a ",
            "{ a ) }",
            "{\"a\": 1}",
            "{ a } b",
            "type A { b: C }",
            "fragment A on B { c }",
            "mutation (",
            "{ \"unfinished }",
            "§ $ -",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
        // Deep ones and circles come to an end.
        assert!(read(&format!("{}a{}", "{a".repeat(100_000), "}".repeat(100_000))).is_some());
        assert!(
            read("{ ...A } fragment A on Q { ...B ...A } fragment B on Q { ...A x }").is_some()
        );
    }

    #[test]
    fn written_values_are_found() {
        let text = r#"query A($a: Int = 5) { user(id: "7", by: {age: -3, tags: ["x", ""]}, up: true, v: $a) @skip(if: false) { say(t: """b""") } }"#;
        let found = literals(text).into_iter();
        let found: Vec<_> = found.map(|own| (own.name, &text[own.at])).collect();
        let expected = [
            ("id", "7"),
            ("age", "-3"),
            ("tags", "x"),
            ("tags", ""),
            ("up", "true"),
            ("t", "b"),
        ];
        assert_eq!(found, expected);
        assert_eq!(literals("{ a(b: \""), []);
        assert_eq!(literals(") } ( ]"), []);
    }

    #[test]
    fn pieces_are_the_whole_text() {
        for text in [
            LONG,
            "ä § \"a\nb $x -1.5e3 -x ... .. \"\"\" b",
            "\"\\",
            "$",
            "-",
        ] {
            let all: String = tokens(text).map(|token| token.text).collect();
            assert_eq!(all, text);
        }
    }

    #[test]
    fn long_lines_are_spread() {
        let expected = r#"query Orders($first: Int = 10, $by: Order = {field: "date", up: true}) @cached(ttl: 5) {
  mine: orders(first: $first, by: $by, tags: ["a", "b"]) @include(if: true) {
    id
    ...Line
    total(in: EUR)
  }
  ... on Query {
    me {
      id
    }
  }
  ...Rest
}
fragment Rest on Query {
  ...Rest
  health
  me {
    name
  }
}
fragment Line on Order {
  orders {
    sku
  }
}"#;
        let spread = indent(LONG).unwrap();
        assert_eq!(spread, expected);
        let small = "query A($a:[Int!]!,$b:B={c:1}){a(x:$a,y:[1,2]){b c}d}";
        let spread_small = indent(small).unwrap();
        for (one, other) in [(LONG, &spread), (small, &spread_small)] {
            let words = |text| -> Vec<String> {
                let all = meaning(text).into_iter();
                all.map(|token| token.text.to_string()).collect()
            };
            assert_eq!(words(one), words(other));
        }
        assert_eq!(indent(&spread), None);
        assert_eq!(indent("{ a }"), None);
        assert_eq!(
            indent("no graphql, but long enough to look like some"),
            None
        );
    }
}
