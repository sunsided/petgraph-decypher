//! Records the function conformance suite from a real Neo4j server.
//!
//! Runs every case of `tests/conformance/cases.rs` on Neo4j 5.26, or on Neo4j
//! 2026.10 with `CYPHER 25` for the families of [`cases::CYPHER25`], with the
//! `functions` graph loaded, and writes each family's results to
//! `tests/conformance/features/<family>.feature` in the openCypher TCK
//! format. `tests/conformance.rs` then checks the engine against these files
//! without a server.
//!
//! The test is opt-in: it returns early unless `NEO4J5_URL` is set. Without
//! `NEO4J25_URL`, it keeps the Cypher 25 families as they are. Start the
//! servers from `docker-compose.yml` (or run `task conformance:record`):
//!
//! ```text
//! docker compose up -d --wait
//! NEO4J5_URL=http://localhost:17474 NEO4J25_URL=http://localhost:17475 \
//!     cargo test --test conformance_record -- --nocapture
//! docker compose down -v
//! ```
//!
//! `NEO4J_USER` and `NEO4J_PASSWORD` default to the compose credentials.

#[path = "conformance/cases.rs"]
mod cases;
#[expect(
    dead_code,
    reason = "the recorder writes TCK values and does not use the value parser"
)]
#[path = "tck/support/value.rs"]
mod value;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value as Json;
use value::{Node, Path, Rel, TckValue};

/// A Neo4j server's HTTP connector.
struct Server {
    /// `host:port`.
    addr: String,
    /// Base64 of `user:password` for basic auth.
    auth: String,
}

/// What Neo4j answered for one query.
enum Answer {
    /// Column names and rows.
    Table(Vec<String>, Vec<Vec<TckValue>>),
    /// A `Neo.ClientError.Statement.<kind>` error and its message.
    Error { kind: String, message: String },
}

fn conformance_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/conformance")
}

/// The server whose URL the environment variable `var` holds, if any.
fn server(var: &str) -> Option<Server> {
    let url = std::env::var(var).ok()?;
    let user = std::env::var("NEO4J_USER").unwrap_or_else(|_| "neo4j".into());
    let password = std::env::var("NEO4J_PASSWORD").unwrap_or_else(|_| "conformance-oracle".into());
    // shortcut: plain HTTP only, add a TLS client if a remote server is ever needed.
    let addr = url
        .strip_prefix("http://")
        .unwrap_or_else(|| panic!("{var} must be an http:// URL, got {url}"))
        .trim_end_matches('/')
        .to_owned();
    Some(Server {
        addr,
        auth: base64(format!("{user}:{password}").as_bytes()),
    })
}

/// Standard base64 with padding, for the basic auth header.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHABET[(n >> (18 - 6 * i)) as usize & 63]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[test]
fn base64_matches_rfc_4648() {
    for (input, encoded) in [
        ("", ""),
        ("f", "Zg=="),
        ("fo", "Zm8="),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg=="),
        (
            "neo4j:conformance-oracle",
            "bmVvNGo6Y29uZm9ybWFuY2Utb3JhY2xl",
        ),
    ] {
        assert_eq!(base64(input.as_bytes()), encoded, "input: {input}");
    }
}

/// Posts `statement` to the Query API, asking for typed JSON, and returns
/// the parsed response body.
fn post(server: &Server, statement: &str) -> Json {
    let body = serde_json::json!({ "statement": statement }).to_string();
    let mut stream = TcpStream::connect(&server.addr)
        .unwrap_or_else(|e| panic!("cannot connect to {}: {e}", server.addr));
    stream
        .set_read_timeout(Some(Duration::from_secs(60)))
        .expect("read timeout");
    // HTTP/1.0: the server closes the connection and sends no chunked body.
    write!(
        stream,
        "POST /db/neo4j/query/v2 HTTP/1.0\r\nHost: {}\r\nAuthorization: Basic {}\r\n\
         Content-Type: application/json\r\nAccept: application/vnd.neo4j.query\r\n\
         Content-Length: {}\r\n\r\n{body}",
        server.addr,
        server.auth,
        body.len()
    )
    .expect("send request");
    let mut response = String::new();
    stream.read_to_string(&mut response).expect("read response");
    let (_, body) = response
        .split_once("\r\n\r\n")
        .unwrap_or_else(|| panic!("malformed response: {response}"));
    serde_json::from_str(body).unwrap_or_else(|e| panic!("bad JSON ({e}): {body}"))
}

/// Runs `statement` and returns its result table or its error.
fn ask(server: &Server, statement: &str) -> Answer {
    let response = post(server, statement);
    if let Some(error) = response["errors"].as_array().and_then(|e| e.first()) {
        let code = error["code"].as_str().unwrap_or_default();
        let message = error["message"].as_str().unwrap_or_default();
        // Some invalid arguments surface as `Neo.DatabaseError.Statement.*`.
        let kind = code
            .strip_prefix("Neo.ClientError.Statement.")
            .or_else(|| code.strip_prefix("Neo.DatabaseError.Statement."))
            .unwrap_or_else(|| panic!("unexpected error for {statement}: {code}: {message}"));
        return Answer::Error {
            kind: kind.to_owned(),
            message: message.lines().next().unwrap_or_default().to_owned(),
        };
    }
    let data = &response["data"];
    let columns = data["fields"]
        .as_array()
        .unwrap_or_else(|| panic!("no fields for {statement}: {response}"))
        .iter()
        .map(|f| f.as_str().expect("field name").to_owned())
        .collect();
    let rows = data["values"]
        .as_array()
        .expect("values")
        .iter()
        .map(|row| row.as_array().expect("row").iter().map(typed).collect())
        .collect();
    Answer::Table(columns, rows)
}

/// A value of the Query API's typed JSON (`{"$type": …, "_value": …}`).
fn typed(json: &Json) -> TckValue {
    let v = &json["_value"];
    let text = || {
        v.as_str()
            .unwrap_or_else(|| panic!("expected a string in {json}"))
    };
    match json["$type"].as_str().unwrap_or_default() {
        "Null" => TckValue::Null,
        "Boolean" => TckValue::Bool(v.as_bool().expect("boolean")),
        "Integer" => TckValue::Int(text().parse().expect("integer")),
        "Float" => TckValue::Float(match text() {
            "NaN" => f64::NAN,
            "Infinity" => f64::INFINITY,
            "-Infinity" => f64::NEG_INFINITY,
            t => t.parse().expect("float"),
        }),
        "String" => TckValue::String(text().to_owned()),
        "List" => TckValue::List(v.as_array().expect("list").iter().map(typed).collect()),
        "Map" => TckValue::Map(properties(v)),
        "Node" => TckValue::Node(node(v)),
        "Relationship" => TckValue::Rel(rel(v)),
        "Path" => TckValue::Path(path(v.as_array().expect("path"))),
        other => panic!("unsupported Query API type {other}: {json}"),
    }
}

fn properties(map: &Json) -> BTreeMap<String, TckValue> {
    map.as_object()
        .expect("map")
        .iter()
        .map(|(k, v)| (k.clone(), typed(v)))
        .collect()
}

fn node(v: &Json) -> Node {
    Node {
        labels: v["_labels"]
            .as_array()
            .expect("labels")
            .iter()
            .map(|l| l.as_str().expect("label").to_owned())
            .collect(),
        properties: properties(&v["_properties"]),
    }
}

fn rel(v: &Json) -> Rel {
    Rel {
        rel_type: v["_type"].as_str().expect("type").to_owned(),
        properties: properties(&v["_properties"]),
    }
}

/// A path: nodes and relationships alternating, starting with a node.
fn path(items: &[Json]) -> Path {
    let element_id = |j: &Json, key: &str| j["_value"][key].as_str().map(str::to_owned);
    let mut hops = Vec::new();
    let mut previous = element_id(&items[0], "_element_id");
    for pair in items[1..].chunks(2) {
        let [r, n] = pair else {
            panic!("a path must end with a node");
        };
        let forward = element_id(r, "_start_node_element_id") == previous;
        previous = element_id(n, "_element_id");
        hops.push((rel(&r["_value"]), forward, node(&n["_value"])));
    }
    Path {
        start: node(&items[0]["_value"]),
        hops,
    }
}

/// A table cell with Gherkin's escapes.
fn cell(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('\n', "\\n")
}

/// A case's scenario name: its function and its query on one line. It is
/// the scenario's id in `known_failures.txt`, so it holds no line number or
/// counter that adding a case would shift.
fn scenario_name(case: &cases::Case) -> String {
    let flat = case.query.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("[{}] {flat}", case.function)
}

/// The scenario of one case with Neo4j's answer as the expectation.
fn scenario(out: &mut String, case: &cases::Case, answer: &Answer) {
    writeln!(out, "  Scenario: {}", scenario_name(case)).unwrap();
    writeln!(out, "    Given the functions graph").unwrap();
    writeln!(out, "    When executing query:\n      \"\"\"").unwrap();
    for line in case.query.lines() {
        writeln!(out, "      {line}").unwrap();
    }
    writeln!(out, "      \"\"\"").unwrap();
    match answer {
        Answer::Table(columns, rows) => {
            let order = if rows.len() <= 1 || case.query.contains("ORDER BY") {
                "in order"
            } else {
                "in any order"
            };
            let lists = if case.unordered_lists {
                ", ignoring element order for lists"
            } else {
                ""
            };
            if rows.is_empty() {
                writeln!(out, "    Then the result should be empty").unwrap();
            } else {
                writeln!(out, "    Then the result should be, {order}{lists}:").unwrap();
                let header: Vec<String> = columns.iter().map(|c| cell(c)).collect();
                writeln!(out, "      | {} |", header.join(" | ")).unwrap();
                for row in rows {
                    let cells: Vec<String> =
                        row.iter().map(|v| cell(&v.canonical(false))).collect();
                    writeln!(out, "      | {} |", cells.join(" | ")).unwrap();
                }
            }
            writeln!(out, "    And no side effects").unwrap();
        }
        Answer::Error { kind, message } => {
            // Neo4j reports type errors it finds while planning as syntax errors.
            let phase = if kind == "SyntaxError" {
                "compile time"
            } else {
                "runtime"
            };
            let detail = message.replace(':', " -");
            let article = if kind.starts_with(['A', 'E', 'I', 'O', 'U']) {
                "an"
            } else {
                "a"
            };
            writeln!(
                out,
                "    Then {article} {kind} should be raised at {phase}: {detail}"
            )
            .unwrap();
        }
    }
    out.push('\n');
}

/// Loads the fixture graph `graph` on `server`, after it deletes all
/// data.
fn reset(server: &Server, graph: &str) {
    for statement in ["MATCH (n) DETACH DELETE n", graph] {
        if let Answer::Error { kind, message } = ask(server, statement) {
            panic!("cannot load the fixture graph: {kind}: {message}");
        }
    }
}

/// Where one family is recorded: the server, its name for the file
/// header, and the prefix of every query.
struct Target<'s> {
    /// The server that runs the cases.
    server: &'s Server,
    /// The server version, for the header of the feature file.
    version: &'static str,
    /// Prepended to each query, e.g. `CYPHER 25 `.
    prefix: &'static str,
}

/// Runs the `cases` of `family` on `target` and writes
/// `features/<family>.feature`.
///
/// # Panics
///
/// Panics on a duplicate case or when the feature file cannot be written.
fn record_family(target: &Target<'_>, family: &str, cases: &[cases::Case]) {
    let mut out = format!(
        "# Generated by tests/conformance_record.rs from {}; do not edit.\n\
         # Re-record with `task conformance:record`.\n\n\
         Feature: Function conformance: {family}\n\n",
        target.version
    );
    let mut names = std::collections::BTreeSet::new();
    for case in cases {
        assert!(
            names.insert(scenario_name(case)),
            "duplicate case: {}",
            scenario_name(case)
        );
        let answer = ask(target.server, &format!("{}{}", target.prefix, case.query));
        scenario(&mut out, case, &answer);
    }

    let path = conformance_dir().join(format!("features/{family}.feature"));
    std::fs::write(&path, out).expect("write feature file");
    println!("{family}: {} scenarios", cases.len());
}

#[test]
fn record_from_neo4j() {
    let Some(stable) = server("NEO4J5_URL") else {
        eprintln!("NEO4J5_URL is not set; not recording the conformance suite");
        return;
    };
    let cypher25 = server("NEO4J25_URL");
    let graph =
        std::fs::read_to_string(conformance_dir().join("graphs/functions/functions.cypher"))
            .expect("fixture graph");
    for server in std::iter::once(&stable).chain(&cypher25) {
        reset(server, &graph);
    }

    let mut total = 0;
    for (family, cases) in cases::families() {
        let target = if cases::CYPHER25.contains(&family) {
            let Some(server) = &cypher25 else {
                eprintln!("NEO4J25_URL is not set; keeping {family}.feature");
                continue;
            };
            Target {
                server,
                version: "Neo4j 2026.10 (CYPHER 25)",
                prefix: "CYPHER 25 ",
            }
        } else {
            Target {
                server: &stable,
                version: "Neo4j 5.26",
                prefix: "",
            }
        };
        record_family(&target, family, &cases);
        total += cases.len();
        // The cases only read, but reload in case one ever writes.
        reset(target.server, &graph);
    }
    println!("recorded {total} scenarios");
}
