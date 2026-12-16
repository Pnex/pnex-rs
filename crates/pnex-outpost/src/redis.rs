//! `redis.inspect`: the state of a Redis or Valkey server. The list of commands is closed
//! and none of them gives a stored value.

use std::time::Duration;

use redis::{
    AsyncConnectionConfig, Client, ConnectionAddr, ErrorKind, IntoConnectionInfo,
    RedisConnectionInfo, RedisError, ServerErrorKind, TlsCertificates, Value as Reply,
};
use serde_json::{json, Map, Value};

use crate::policy::{Action, Cache, Tls};
use crate::sql::Rows;

/// The words of a command that the policy fixes, and how many arguments follow.
const COMMANDS: &[(&[&str], usize)] = &[
    (&["INFO"], 1),
    (&["DBSIZE"], 0),
    (&["LATENCY", "LATEST"], 0),
    (&["SLOWLOG", "GET"], 1),
    (&["MEMORY", "USAGE"], 1),
    (&["XINFO", "GROUPS"], 1),
    (&["EXISTS"], 1),
    (&["TYPE"], 1),
    (&["TTL"], 1),
    (&["STRLEN"], 1),
    (&["LLEN"], 1),
    (&["SCARD"], 1),
    (&["HLEN"], 1),
    (&["ZCARD"], 1),
    (&["XLEN"], 1),
];

/// Whether the command is one of those above, written as they are.
pub fn inspects(words: &[String]) -> bool {
    COMMANDS.iter().any(|(verb, args)| {
        words.len() == verb.len() + args && verb.iter().zip(words).all(|(v, w)| v == w)
    })
}

fn code_of(e: RedisError) -> &'static str {
    let code = match e.kind() {
        ErrorKind::AuthenticationFailed => "credentials_refused",
        ErrorKind::Server(ServerErrorKind::NoPerm) => "denied_by_source",
        ErrorKind::Server(_) => "query_invalid",
        _ if e.is_timeout() => "timeout",
        _ if e.code() == Some("WRONGPASS") => "credentials_refused",
        _ if e.code().is_some() => "query_invalid",
        _ => "source_unreachable",
    };
    tracing::warn!(code, "read refused by the cache");
    code
}

fn client(target: &Cache) -> Result<Client, &'static str> {
    let mut login = RedisConnectionInfo::default()
        .set_db(target.database)
        .set_password(crate::secret(&target.password_file)?)
        .set_skip_set_lib_name();
    if let Some(name) = &target.username {
        login = login.set_username(name);
    }
    let (host, port) = (target.host.clone(), target.port);
    let info = |addr: ConnectionAddr| {
        addr.into_connection_info()
            .map(|i| i.set_redis_settings(login.clone()))
            .map_err(|_| "query_invalid")
    };
    if target.tls == Tls::Disable {
        return Client::open(info(ConnectionAddr::Tcp(host, port))?).map_err(code_of);
    }
    // Fails when another part of the process already chose one, which serves as well.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let root_cert = match &target.ca_file {
        Some(file) => Some(std::fs::read(file).map_err(|_| "credentials_unreadable")?),
        None => None,
    };
    let addr = ConnectionAddr::TcpTls {
        host,
        port,
        insecure: false,
        tls_params: None,
    };
    let certs = TlsCertificates {
        client_tls: None,
        root_cert,
    };
    Client::build_with_tls(info(addr)?, certs).map_err(code_of)
}

fn text(v: &Reply) -> Option<String> {
    match v {
        Reply::BulkString(b) => Some(String::from_utf8_lossy(b).into_owned()),
        Reply::SimpleString(s) => Some(s.clone()),
        Reply::VerbatimString { text, .. } => Some(text.clone()),
        _ => None,
    }
}

fn value(v: &Reply) -> Value {
    match v {
        Reply::Int(n) => json!(n),
        Reply::Array(items) => items.iter().map(value).collect(),
        Reply::Okay => json!("OK"),
        _ => text(v).map_or(Value::Null, Value::String),
    }
}

/// `name:value` lines, as `INFO` writes them.
fn fields(info: &str) -> Map<String, Value> {
    info.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.to_string(), json!(v.trim_end())))
        .collect()
}

fn rows_of(verb: &str, reply: &Reply) -> Vec<Value> {
    let items = match reply {
        Reply::Array(items) => items.as_slice(),
        _ => &[],
    };
    let parts = |v: &Reply| match value(v) {
        Value::Array(a) => a,
        _ => Vec::new(),
    };
    let at = |p: &[Value], i: usize| p.get(i).cloned().unwrap_or_default();
    match verb {
        "INFO" => vec![Value::Object(fields(&text(reply).unwrap_or_default()))],
        // The arguments of a slow command hold data: only its name leaves.
        "SLOWLOG" => items
            .iter()
            .map(parts)
            .map(|p| json!({ "id": at(&p, 0), "at": at(&p, 1), "micros": at(&p, 2), "command": p.get(3).and_then(|c| c.get(0)) }))
            .collect(),
        "LATENCY" => items
            .iter()
            .map(parts)
            .map(|p| json!({ "event": at(&p, 0), "at": at(&p, 1), "latest_ms": at(&p, 2), "max_ms": at(&p, 3) }))
            .collect(),
        // Name, value, name, value…
        "XINFO" => items
            .iter()
            .map(parts)
            .map(|p| {
                p.as_chunks::<2>()
                    .0
                    .iter()
                    .filter_map(|[k, v]| Some((k.as_str()?.to_string(), v.clone())))
                    .collect::<Map<_, _>>()
                    .into()
            })
            .collect(),
        _ => vec![json!({ "value": value(reply) })],
    }
}

pub async fn inspect(
    target: &Cache,
    action: &Action,
    words: &[String],
) -> Result<Rows, &'static str> {
    let client = client(target)?;
    let limit = Duration::from_secs(action.timeout_secs);
    let config = AsyncConnectionConfig::new()
        .set_connection_timeout(Some(Duration::from_secs(10)))
        .set_response_timeout(Some(limit));
    let mut conn = client
        .get_multiplexed_async_connection_with_config(&config)
        .await
        .map_err(code_of)?;
    if !target.allow_primary {
        let info: String = redis::cmd("INFO")
            .arg("replication")
            .query_async(&mut conn)
            .await
            .map_err(code_of)?;
        if fields(&info).get("role") != Some(&json!("slave")) {
            return Err("target_is_primary");
        }
    }
    let mut cmd = redis::cmd(&words[0]);
    cmd.arg(&words[1..]);
    let reply: Reply = cmd.query_async(&mut conn).await.map_err(code_of)?;
    let mut out = Rows::default();
    for row in rows_of(&words[0], &reply) {
        if !out.push(row, action.max_rows) {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bulk(s: &str) -> Reply {
        Reply::BulkString(s.into())
    }

    #[test]
    fn only_the_listed_commands_pass() {
        let ok = |c: &str| inspects(&c.split(' ').map(str::to_string).collect::<Vec<_>>());
        assert!(ok("INFO memory") && ok("DBSIZE") && ok("SLOWLOG GET 10"));
        for c in [
            "GET k",
            "KEYS *",
            "FLUSHALL",
            "SLOWLOG RESET",
            "MEMORY PURGE",
            "INFO",
            "{{verb}} k",
            "EXISTS a b",
            "CONFIG GET requirepass",
            "info memory",
        ] {
            assert!(!ok(c), "{c}");
        }
        assert!(!inspects(&[]));
    }

    #[test]
    fn a_slow_command_gives_its_name_without_its_arguments() {
        let entry = Reply::Array(vec![
            Reply::Int(1),
            Reply::Int(1_700_000_000),
            Reply::Int(42),
            Reply::Array(vec![bulk("SET"), bulk("session"), bulk("private")]),
        ]);
        let rows = rows_of("SLOWLOG", &Reply::Array(vec![entry]));
        assert_eq!(rows[0]["command"], "SET");
        assert!(!rows[0].to_string().contains("private"));
    }

    #[test]
    fn info_becomes_one_row() {
        let rows = rows_of(
            "INFO",
            &bulk("# Memory\r\nused_memory:10\r\npolicy:noeviction\r\n"),
        );
        assert_eq!(
            rows,
            [json!({ "used_memory": "10", "policy": "noeviction" })]
        );
    }
}
