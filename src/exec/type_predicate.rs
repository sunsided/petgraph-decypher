//! `x IS [NOT] :: <type>`: whether a value has a GQL type.
//!
//! decypher gives the type as normalized text (`LIST<INTEGER NOT NULL>`,
//! with synonyms such as `INT` or `ARRAY<…>` kept). [`parse`] reads that
//! text into a [`Union`], and [`Union::accepts`] tests a value against it.

use crate::error::CypherError;
use crate::value::Value;

/// One member of a type union, without its nullability.
#[derive(Debug, Clone, PartialEq)]
enum Member {
    /// `ANY`, `ANY VALUE`: every value.
    Any,
    /// `NOTHING`: no value.
    Nothing,
    /// `NULL`: only `null`.
    Null,
    /// `BOOLEAN`, `BOOL`.
    Boolean,
    /// `STRING`, `VARCHAR`.
    String,
    /// `INTEGER` and its synonyms (`INT`, `INT64`, `SIGNED INTEGER`, …).
    Integer,
    /// `FLOAT`, `FLOAT64`.
    Float,
    /// `NODE`, `ANY NODE`, `VERTEX`, `ANY VERTEX`.
    Node,
    /// `RELATIONSHIP`, `EDGE` and their `ANY` forms.
    Relationship,
    /// `MAP`, `ANY MAP`.
    Map,
    /// `PATH`.
    Path,
    /// `PROPERTY VALUE`, `ANY PROPERTY VALUE`: a value that a property can
    /// store.
    PropertyValue,
    /// `LIST<…>`, `ARRAY<…>`, with the element type.
    List(Box<Union>),
    /// A type that no value of this crate has: temporal types, `POINT` and
    /// `VECTOR<…>`.
    Unrepresented,
}

/// A union of types (`INTEGER | STRING`, `ANY<…>`). A single type is a
/// union of one member.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Union {
    /// The members. Never empty.
    members: Vec<Member>,
    /// Whether `null` is a value of the union: `false` after `NOT NULL`
    /// or `!`, and for `NOTHING`.
    nullable: bool,
}

impl Union {
    /// Whether `value` is a value of the type.
    pub(crate) fn accepts(&self, value: &Value) -> bool {
        if value.is_null() {
            return self.nullable;
        }

        self.members.iter().any(|m| m.accepts(value))
    }
}

impl Member {
    /// Whether the non-null `value` is a value of the member.
    fn accepts(&self, value: &Value) -> bool {
        match (self, value) {
            (Member::Any, _)
            | (Member::Boolean, Value::Boolean(_))
            | (Member::String, Value::String(_))
            | (Member::Integer, Value::Integer(_))
            | (Member::Float, Value::Float(_))
            | (Member::Node, Value::Node(_))
            | (Member::Relationship, Value::Relationship(_))
            | (Member::Map, Value::Map(_))
            | (Member::Path, Value::Path(_)) => true,
            (Member::PropertyValue, v) => v.is_property_value(),
            (Member::List(inner), Value::List(items)) => items.iter().all(|v| inner.accepts(v)),
            _ => false,
        }
    }
}

/// Parses the normalized type text of an `IS ::` predicate.
///
/// # Errors
///
/// Returns [`CypherError::InvalidQuery`] for text that is not a type, and
/// for a type that nests deeper than [`MAX_DEPTH`].
pub(crate) fn parse(text: &str) -> Result<Union, CypherError> {
    let tokens = tokenize(text);
    let mut parser = Parser {
        tokens: &tokens,
        at: 0,
        depth: 0,
    };
    let union = parser.union()?;
    if parser.at == tokens.len() {
        Ok(union)
    } else {
        Err(invalid(text))
    }
}

/// The error for type text that [`parse`] cannot read.
fn invalid(text: &str) -> CypherError {
    CypherError::InvalidQuery(format!("unknown type `{text}`"))
}

/// Splits type text into words, numbers and the symbols `<`, `>`, `|`,
/// `!`, `(`, `)` and `,`.
fn tokenize(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices() {
        if c.is_alphanumeric() || c == '_' {
            start.get_or_insert(i);
            continue;
        }

        if let Some(s) = start.take() {
            tokens.push(&text[s..i]);
        }
        if !c.is_whitespace() {
            tokens.push(&text[i..i + c.len_utf8()]);
        }
    }

    if let Some(s) = start {
        tokens.push(&text[s..]);
    }

    tokens
}

/// The deepest nesting of `LIST<…>` and `ANY<…>` that [`parse`] reads.
/// It bounds the recursion of the parser and of [`Union::accepts`].
const MAX_DEPTH: usize = 64;

/// A recursive descent parser over the tokens of type text.
///
/// The recursion depth is at most [`MAX_DEPTH`].
struct Parser<'t> {
    /// The tokens, from [`tokenize`].
    tokens: &'t [&'t str],
    /// The index of the next token.
    at: usize,
    /// The number of open `LIST<` and `ANY<`.
    depth: usize,
}

impl Parser<'_> {
    /// The next token, if any, without consuming it.
    fn peek(&self) -> Option<&str> {
        self.tokens.get(self.at).copied()
    }

    /// Consumes the next tokens when they are `words`, in order.
    fn eat(&mut self, words: &[&str]) -> bool {
        let end = self.at + words.len();
        let hit = self.tokens.get(self.at..end) == Some(words);
        if hit {
            self.at = end;
        }

        hit
    }

    /// The error for the text at the current token.
    fn error(&self) -> CypherError {
        invalid(&self.tokens.join(" "))
    }

    /// `member [NOT NULL | !] (| member [NOT NULL | !])*`.
    ///
    /// Each member of a union carries its own `NOT NULL`. The union is
    /// nullable when a member is.
    fn union(&mut self) -> Result<Union, CypherError> {
        let mut members = Vec::new();
        let mut nullable = false;
        loop {
            let (member, member_nullable) = self.nullable_member()?;
            members.extend(member.members);
            nullable |= member_nullable;
            if !self.eat(&["|"]) {
                break;
            }
        }

        Ok(Union { members, nullable })
    }

    /// One union member with its optional `NOT NULL` or `!`, as a union
    /// (`ANY<…>` adds several members) and whether it accepts `null`.
    fn nullable_member(&mut self) -> Result<(Union, bool), CypherError> {
        let union = self.member()?;
        let not_null = self.eat(&["NOT", "NULL"]) || self.eat(&["!"]);
        let nullable = union.nullable && !not_null;
        Ok((union, nullable))
    }

    /// One type name, or `ANY<…>`, as a union.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] for unknown text, and for
    /// nesting deeper than [`MAX_DEPTH`].
    fn member(&mut self) -> Result<Union, CypherError> {
        if self.eat(&["ANY", "<"]) {
            return self.nested();
        }

        if self.eat(&["LIST", "<"]) || self.eat(&["ARRAY", "<"]) {
            let list = Member::List(Box::new(self.nested()?));
            return Ok(single(list, true));
        }

        if self.eat(&["VECTOR"]) {
            self.skip_vector_arguments()?;
            return Ok(single(Member::Unrepresented, true));
        }

        let Some((member, len)) = named_member(self.tokens.get(self.at..).unwrap_or(&[])) else {
            return Err(self.error());
        };
        self.at += len;
        let nullable = !matches!(member, Member::Nothing);
        Ok(single(member, nullable))
    }

    /// The union inside `ANY<…>` or `LIST<…>`, after the `<`, up to and
    /// with the closing `>`.
    fn nested(&mut self) -> Result<Union, CypherError> {
        if self.depth == MAX_DEPTH {
            return Err(CypherError::InvalidQuery(format!(
                "a type can nest at most {MAX_DEPTH} levels"
            )));
        }

        self.depth += 1;
        let inner = self.union()?;
        self.depth -= 1;
        if self.eat(&[">"]) {
            Ok(inner)
        } else {
            Err(self.error())
        }
    }

    /// Consumes the optional `<coordinate type>` and `(dimension)` of
    /// `VECTOR`. No value of this crate is a vector, so they are not read.
    fn skip_vector_arguments(&mut self) -> Result<(), CypherError> {
        for (open, close) in [("<", ">"), ("(", ")")] {
            if self.eat(&[open]) {
                while self.peek().is_some_and(|t| t != close) {
                    self.at += 1;
                }
                if !self.eat(&[close]) {
                    return Err(self.error());
                }
            }
        }

        Ok(())
    }
}

/// A union of one member.
fn single(member: Member, nullable: bool) -> Union {
    Union {
        members: vec![member],
        nullable,
    }
}

/// The type names, each as its words and its member. Longer names come
/// before their prefixes, so the first match is the longest one.
const NAMES: &[(&[&str], Member)] = &[
    (&["ANY", "PROPERTY", "VALUE"], Member::PropertyValue),
    (&["PROPERTY", "VALUE"], Member::PropertyValue),
    (&["ANY", "VALUE"], Member::Any),
    (&["ANY", "NODE"], Member::Node),
    (&["ANY", "VERTEX"], Member::Node),
    (&["ANY", "RELATIONSHIP"], Member::Relationship),
    (&["ANY", "EDGE"], Member::Relationship),
    (&["ANY", "MAP"], Member::Map),
    (&["ANY"], Member::Any),
    (&["NOTHING"], Member::Nothing),
    (&["NULL"], Member::Null),
    (&["BOOLEAN"], Member::Boolean),
    (&["BOOL"], Member::Boolean),
    (&["STRING"], Member::String),
    (&["VARCHAR"], Member::String),
    (&["SIGNED", "INTEGER"], Member::Integer),
    (&["INTEGER64"], Member::Integer),
    (&["INTEGER"], Member::Integer),
    (&["INT64"], Member::Integer),
    (&["INT"], Member::Integer),
    (&["FLOAT64"], Member::Float),
    (&["FLOAT"], Member::Float),
    (&["NODE"], Member::Node),
    (&["VERTEX"], Member::Node),
    (&["RELATIONSHIP"], Member::Relationship),
    (&["EDGE"], Member::Relationship),
    (&["MAP"], Member::Map),
    (&["PATH"], Member::Path),
    (&["DATE"], Member::Unrepresented),
    (&["DURATION"], Member::Unrepresented),
    (&["POINT"], Member::Unrepresented),
    (&["LOCAL", "DATETIME"], Member::Unrepresented),
    (&["LOCAL", "TIME"], Member::Unrepresented),
    (&["ZONED", "DATETIME"], Member::Unrepresented),
    (&["ZONED", "TIME"], Member::Unrepresented),
    (
        &["TIMESTAMP", "WITHOUT", "TIME", "ZONE"],
        Member::Unrepresented,
    ),
    (
        &["TIMESTAMP", "WITH", "TIME", "ZONE"],
        Member::Unrepresented,
    ),
    (&["TIME", "WITHOUT", "TIME", "ZONE"], Member::Unrepresented),
    (&["TIME", "WITH", "TIME", "ZONE"], Member::Unrepresented),
];

/// The member whose name starts `tokens`, and the number of tokens of the
/// name.
fn named_member(tokens: &[&str]) -> Option<(Member, usize)> {
    NAMES
        .iter()
        .find(|(words, _)| tokens.starts_with(words))
        .map(|(words, member)| (member.clone(), words.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The truth table that Neo4j 2026.10 gives for `IS ::`: each value,
    /// type and expected result.
    #[test]
    fn matches_neo4j() {
        let one = Value::from(1);
        let null = Value::Null;
        let list = |items: &[Value]| Value::List(items.to_vec());
        let cases = [
            (one.clone(), "INTEGER", true),
            (null.clone(), "INTEGER", true),
            (null.clone(), "INTEGER NOT NULL", false),
            (null.clone(), "INTEGER!", false),
            (list(&[one.clone(), null.clone()]), "LIST<INTEGER>", true),
            (
                list(&[one.clone(), null.clone()]),
                "LIST<INTEGER NOT NULL>",
                false,
            ),
            (
                list(&[one.clone(), Value::from("a")]),
                "LIST<INTEGER | STRING>",
                true,
            ),
            (one.clone(), "ANY<INTEGER | STRING>", true),
            (one.clone(), "BOOLEAN | INT", true),
            (null.clone(), "NOTHING", false),
            (null.clone(), "NULL", true),
            (list(&[]), "LIST<NOTHING>", true),
            (list(std::slice::from_ref(&null)), "LIST<NOTHING>", false),
            (list(std::slice::from_ref(&null)), "LIST<NULL>", true),
            (one.clone(), "ANY PROPERTY VALUE", true),
            (list(&[one.clone(), null.clone()]), "PROPERTY VALUE", false),
            (one.clone(), "SIGNED INTEGER", true),
            (null.clone(), "TIMESTAMP WITH TIME ZONE", true),
            (one.clone(), "DATE", false),
            (list(&[]), "LIST<VECTOR<INTEGER>(3)>", true),
            (list(&[list(&[one])]), "ARRAY<LIST<INT>>", true),
        ];
        for (value, text, expected) in cases {
            let got = parse(text).expect("the type parses").accepts(&value);
            assert_eq!(got, expected, "{value} IS :: {text}");
        }
    }

    /// Text that is not a type is an error, not `false`.
    #[test]
    fn rejects_unknown_types() {
        let deep = format!("{}INTEGER{}", "LIST<".repeat(65), ">".repeat(65));
        assert!(parse(&deep).is_err());
        let limit = format!("{}INTEGER{}", "LIST<".repeat(64), ">".repeat(64));
        assert!(parse(&limit).is_ok());
        assert!(parse("NUMBER").is_err());
        assert!(parse("LIST<INTEGER").is_err());
        assert!(parse("INTEGER STRING").is_err());
    }
}
