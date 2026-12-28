//! Named requests from the OpenAPI document of a service (connector-catalog.md D1282):
//! OpenAPI 2.0, 3.0 and 3.1. Pure logic: the caller reads the document and saves the
//! result. What it cannot write is refused with its reason, never left out in silence.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use serde_json::{json, Map, Value};

use crate::connectors::rest::Paging;
use crate::connectors::{ConnectorKind, PackConnector, RestAuth, RestSettings};
use crate::named_query::{
    folder_ok, HttpMethod, HttpRequest, NamedParam, NamedQuery, ParamKind, QueryKind, QueryMode,
    QueryPaging, PARAMS_MAX,
};

/// References followed one after the other, and levels of `allOf`.
const DEPTH_MAX: usize = 12;
/// Parts of an `allOf` read at the first level.
const ALL_OF_MAX: usize = 20;
/// Rows a page asks for, and pages one run reads, unless the caller says otherwise.
const PAGE_SIZE: u64 = 50;
const PAGES: u64 = 5;

/// Headers the client writes itself.
const OWN_HEADERS: [&str; 6] = [
    "accept",
    "accept-encoding",
    "authorization",
    "content-length",
    "content-type",
    "user-agent",
];
const SIZE_NAMES: [&str; 13] = [
    "per_page",
    "page_size",
    "limit",
    "size",
    "max_results",
    "rows",
    "top",
    "count",
    "max",
    "page_limit",
    "results_per_page",
    "perpage",
    "ps",
];
const PAGE_NAMES: [&str; 4] = ["page", "page_number", "page_no", "pagenumber"];
/// A page only when the document says it counts from 1.
const PAGE_FROM_ONE_NAMES: [&str; 2] = ["page_index", "p"];
const OFFSET_NAMES: [&str; 5] = ["offset", "skip", "start_at", "start", "first"];
const CURSOR_NAMES: [&str; 12] = [
    "cursor",
    "page_token",
    "next_token",
    "continuation_token",
    "start_cursor",
    "after",
    "next_cursor",
    "marker",
    "page_cursor",
    "next_page_token",
    "continue",
    "since",
];
const NEXT_NAMES: [&str; 10] = [
    "next_cursor",
    "next_page_token",
    "next_token",
    "next_marker",
    "continuation_token",
    "end_cursor",
    "next_page_cursor",
    "cursor",
    "continue",
    "since",
];
/// Ends of a path that name no list: `/issues/search` gives issues.
const VERBS: [&str; 2] = ["search", "list"];
const LIST_NAMES: [&str; 11] = [
    "data", "items", "results", "result", "value", "values", "records", "entries", "rows",
    "features", "content",
];

#[derive(Debug, Clone, Serialize)]
pub struct Imported {
    pub connector: PackConnector,
    /// Why the connector cannot sign in yet (`oauth2_consent`, `key_in_url`…).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auth_missing: Option<String>,
    pub requests: Vec<Converted>,
    pub refused: Vec<Refused>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Converted {
    pub query: NamedQuery,
    /// Optional parameters of the service this request does not offer.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// A list whose next pages PNeX does not know how to ask for.
    pub first_page_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Refused {
    /// `GET /items/{id}`
    pub operation: String,
    pub reason: String,
}

/// Every operation of `doc`, on a connector named `connector`. `None`: the document is
/// not an OpenAPI one.
pub fn import(doc: &Value, connector: &str) -> Option<Imported> {
    let paths = doc.get("paths")?.as_object()?;
    doc.get("openapi").or_else(|| doc.get("swagger"))?;
    let spec = Spec {
        doc,
        v2: doc.get("swagger").is_some(),
    };
    let (auth, user, auth_missing, auth_headers) = spec.auth();
    let mut out = Imported {
        connector: spec.connector(connector, auth, user),
        auth_missing,
        requests: Vec::new(),
        refused: Vec::new(),
    };
    let title = folder_part(doc["info"]["title"].as_str().unwrap_or(connector));
    let (mut keys, mut names) = (BTreeSet::new(), BTreeSet::new());
    for (path, item) in paths {
        let item = spec.deref(item);
        for (method, wire) in [
            (HttpMethod::Get, "get"),
            (HttpMethod::Post, "post"),
            (HttpMethod::Put, "put"),
            (HttpMethod::Patch, "patch"),
            (HttpMethod::Delete, "delete"),
        ] {
            let Some(op) = item.get(wire).filter(|o| o.is_object()) else {
                continue;
            };
            let refused = |reason: String| Refused {
                operation: format!("{} {path}", wire.to_uppercase()),
                reason,
            };
            let built = spec.request(path, item, op, method, &auth_headers);
            let (mut query, left_out, first_page_only) = match built {
                Ok(b) => b,
                Err(reason) => {
                    out.refused.push(refused(reason));
                    continue;
                }
            };
            let id = op["operationId"].as_str().filter(|s| !s.trim().is_empty());
            let key = id.map_or_else(|| snake(&format!("{wire} {path}")), snake);
            query.key = unique(&mut keys, &key, 64);
            let name = op["summary"].as_str().or(id).unwrap_or(&query.key);
            query.name = named(&mut names, name, &query.key);
            query.description = short(op["description"].as_str().unwrap_or(""), 500);
            let tag = op["tags"][0].as_str().map(folder_part).unwrap_or_default();
            query.folder = match tag.is_empty() {
                true => title.clone(),
                false => format!("{title}/{tag}"),
            };
            if !folder_ok(&query.folder) {
                query.folder.clear();
            }
            query.connector = connector.into();
            // The server checks again: this says which operation, before anything is saved.
            match query.violations().first() {
                Some(v) => out.refused.push(refused(format!("form:{v}"))),
                None => out.requests.push(Converted {
                    query,
                    left_out,
                    first_page_only,
                }),
            }
        }
    }
    Some(out)
}

/// Why an operation is refused.
type Reason = String;

struct Spec<'a> {
    doc: &'a Value,
    v2: bool,
}

/// The parameters of a request while it is built.
#[derive(Default)]
struct Params {
    all: Vec<NamedParam>,
    taken: BTreeSet<String>,
}

impl Params {
    fn add(&mut self, wire: &str, mut p: NamedParam) -> String {
        p.name = unique(&mut self.taken, &snake(wire), 64);
        let token = format!("{{{{{}}}}}", p.name);
        self.all.push(p);
        token
    }
}

static NULL: Value = Value::Null;

impl<'a> Spec<'a> {
    /// `v`, or what its local `$ref` points at.
    fn deref(&self, v: &'a Value) -> &'a Value {
        let mut v = v;
        for _ in 0..DEPTH_MAX {
            let Some(r) = v.get("$ref").and_then(Value::as_str) else {
                return v;
            };
            v = r
                .strip_prefix('#')
                .and_then(|p| self.doc.pointer(p))
                .unwrap_or(&NULL);
        }
        &NULL
    }

    /// The properties of a schema, those of its `allOf` included.
    fn properties(&self, schema: &'a Value, depth: usize) -> BTreeMap<&'a str, &'a Value> {
        let schema = self.deref(schema);
        let mut out = BTreeMap::new();
        for part in all_of(schema, depth) {
            out.extend(self.properties(part, depth + 1));
        }
        for (k, v) in schema["properties"].as_object().into_iter().flatten() {
            out.insert(k.as_str(), self.deref(v));
        }
        out
    }

    fn is_list(&self, schema: &'a Value) -> bool {
        let s = self.deref(schema);
        kind_of(s) == "array" || s.get("items").is_some()
    }

    fn connector(&self, name: &str, auth: RestSettings, username: String) -> PackConnector {
        let mut out = PackConnector {
            name: name.into(),
            kind: ConnectorKind::Rest,
            host: String::new(),
            port: 443,
            database: String::new(),
            username,
            tls: true,
            rest: None,
            webhook: None,
        };
        let mut rest = auth;
        let address = self.server();
        // A path alone: the org gives the host of its own server.
        let url = url::Url::parse(&address).ok();
        let path = match &url {
            Some(u) => {
                out.host = u.host_str().unwrap_or_default().into();
                out.tls = u.scheme() != "http";
                out.port = u.port_or_known_default().unwrap_or(443).into();
                u.path().to_string()
            }
            None => address,
        };
        let path = path.trim_end_matches('/');
        if crate::connectors::clean_path(path) {
            rest.base_path = path.into();
        }
        out.rest = Some(rest);
        out
    }

    /// The first server, its variables at their default.
    fn server(&self) -> String {
        if self.v2 {
            let base = self.doc["basePath"].as_str().unwrap_or("/");
            let Some(host) = self.doc["host"].as_str().filter(|h| !h.is_empty()) else {
                return base.into();
            };
            let schemes = self.doc["schemes"].as_array();
            let plain = schemes.is_some_and(|s| !s.is_empty() && !s.contains(&json!("https")));
            let scheme = if plain { "http" } else { "https" };
            return format!("{scheme}://{host}{base}");
        }
        let server = &self.doc["servers"][0];
        let mut url = server["url"].as_str().unwrap_or("/").to_string();
        for (k, v) in server["variables"].as_object().into_iter().flatten() {
            let default = v["default"].as_str().unwrap_or_default();
            url = url.replace(&format!("{{{k}}}"), default);
        }
        url
    }

    /// The first way to sign in PNeX has, its fixed user, what is missing otherwise, and the
    /// headers the schemes and `x-pnex-headers` of the document use. `x-pnex-prefix` and
    /// `x-pnex-username` on a
    /// scheme come from the selection, never from a guess (D1568).
    fn auth(&self) -> (RestSettings, String, Option<String>, BTreeSet<String>) {
        let declared = match self.v2 {
            true => &self.doc["securityDefinitions"],
            false => &self.doc["components"]["securitySchemes"],
        };
        let schemes: Vec<&Value> = declared
            .as_object()
            .into_iter()
            .flatten()
            .map(|(_, s)| self.deref(s))
            .collect();
        let mut headers: BTreeSet<String> = schemes
            .iter()
            .filter(|s| s["in"] == "header")
            .filter_map(|s| s["name"].as_str())
            .map(str::to_ascii_lowercase)
            .collect();
        let mut missing = None;
        let mut best: Option<(u8, RestSettings, String)> = None;
        for s in &schemes {
            let word = |k: &str| s[k].as_str().unwrap_or_default().to_ascii_lowercase();
            let mut set = RestSettings::default();
            let rank = match (word("type").as_str(), word("in").as_str()) {
                ("apikey", "header") => {
                    set.auth = RestAuth::Header;
                    set.header_name = s["name"].as_str().unwrap_or_default().into();
                    set.header_prefix = s["x-pnex-prefix"].as_str().unwrap_or_default().into();
                    1
                }
                ("http", _) if word("scheme") == "bearer" => {
                    set.auth = RestAuth::Bearer;
                    0
                }
                ("http", _) if word("scheme") == "basic" => {
                    set.auth = RestAuth::Basic;
                    2
                }
                ("basic", _) => {
                    set.auth = RestAuth::Basic;
                    2
                }
                ("oauth2", _) => match self.client_credentials(s) {
                    Some(url) => {
                        set.auth = RestAuth::Oauth2ClientCredentials;
                        set.token_url = url.into();
                        3
                    }
                    None => {
                        missing = missing.or(Some("oauth2_consent"));
                        continue;
                    }
                },
                ("apikey", "query") => {
                    missing = Some("key_in_url");
                    continue;
                }
                _ => {
                    missing = missing.or(Some("other"));
                    continue;
                }
            };
            if best.as_ref().is_none_or(|(r, _, _)| rank < *r) {
                let user = s["x-pnex-username"].as_str().unwrap_or_default().into();
                best = Some((rank, set, user));
            }
        }
        let (mut set, user, missing) = match best {
            Some((_, set, user)) => (set, user, None),
            None => (RestSettings::default(), String::new(), missing),
        };
        // Headers the service asks on every call, given by the selection (D1570): an
        // operation that requires one is then whole.
        for (k, v) in self.doc["x-pnex-headers"].as_object().into_iter().flatten() {
            if let Some(v) = v.as_str() {
                set.headers.insert(k.clone(), v.into());
                headers.insert(k.to_ascii_lowercase());
            }
        }
        (set, user, missing.map(str::to_string), headers)
    }

    fn client_credentials(&self, scheme: &'a Value) -> Option<&'a str> {
        let url = match self.v2 {
            true if scheme["flow"] == "application" => &scheme["tokenUrl"],
            true => &NULL,
            false => &scheme["flows"]["clientCredentials"]["tokenUrl"],
        };
        url.as_str().filter(|u| u.starts_with("https://"))
    }

    fn request(
        &self,
        path: &str,
        item: &'a Value,
        op: &'a Value,
        method: HttpMethod,
        auth_headers: &BTreeSet<String>,
    ) -> Result<(NamedQuery, Vec<String>, bool), Reason> {
        // The selection may declare that a `POST` changes nothing, with its records and paging
        // (D1286), or the paging a `GET` spec leaves out (D1564): the import never guesses it.
        let declared_read = Some(&op["x-pnex-read"])
            .filter(|d| matches!(method, HttpMethod::Get | HttpMethod::Post) && d.is_object());
        let get = method == HttpMethod::Get;
        let reads = get || declared_read.is_some();
        // The operation's own declaration of a parameter wins over the path's.
        let mut declared: BTreeMap<(&str, &str), &Value> = BTreeMap::new();
        let mut order = Vec::new();
        for from in [item, op] {
            for p in from["parameters"].as_array().into_iter().flatten() {
                let p = self.deref(p);
                let (Some(place), Some(name)) = (p["in"].as_str(), p["name"].as_str()) else {
                    continue;
                };
                if declared.insert((place, name), p).is_none() {
                    order.push((place, name));
                }
            }
        }
        let mut params = Params::default();
        let mut request = HttpRequest {
            method,
            path: self.path(path, &declared, &mut params)?,
            ..Default::default()
        };
        for (_, name) in order.iter().filter(|(place, _)| *place == "header") {
            let p = declared[&("header", *name)];
            let low = name.to_ascii_lowercase();
            if p["required"] != true
                || OWN_HEADERS.contains(&low.as_str())
                || auth_headers.contains(&low)
            {
                continue;
            }
            let fixed = self.fixed(p).ok_or_else(|| format!("header:{name}"))?;
            request.headers.insert(name.to_string(), fixed);
        }
        self.body(op, &declared, get, &mut params, &mut request)?;
        let answer = self.answer(op, reads)?;

        let query: Vec<&str> = order
            .iter()
            .filter(|(place, _)| *place == "query")
            .map(|(_, name)| *name)
            .collect();
        let schema_of = |name: &str| self.param_schema(declared[&("query", name)]);
        let mut records = String::new();
        let (mut paging, mut paged) = (None, Vec::new());
        let mut first_page_only = false;
        if let Some(schema) = answer.schema.filter(|_| reads) {
            let list = self.list_in(schema, path);
            records = list.clone().unwrap_or_default();
            if list.is_some() {
                let found = self.paging(&query, &schema_of, schema, answer.link);
                first_page_only = found.is_none() && self.looks_paged(&query, schema);
                if let Some((p, used)) = found {
                    (paging, paged) = (Some(p), used);
                }
            }
        }

        if let Some(d) = declared_read {
            records = d["records"].as_str().unwrap_or_default().to_string();
            paging = match d.get("paging") {
                Some(p) => {
                    Some(serde_json::from_value(p.clone()).map_err(|_| "x-pnex-read".to_string())?)
                }
                None => None,
            };
            first_page_only = false;
        }

        // Room for the two parameters of the paging.
        let reserved = match &paging {
            Some(p) if p.page_size.is_some() => 2,
            Some(_) => 1,
            None => 0,
        };
        let mut left_out = Vec::new();
        let (needed, offered): (Vec<&str>, Vec<&str>) = query
            .into_iter()
            .filter(|n| !paged.iter().any(|p| p == n))
            .partition(|n| declared[&("query", *n)]["required"] == true);
        for name in needed.into_iter().chain(offered) {
            let p = declared[&("query", name)];
            let required = p["required"] == true;
            let wanted = request.query.len() < crate::connectors::rest::PARAMS_MAX
                && params.all.len() + reserved < PARAMS_MAX
                && crate::connectors::rest::param_ok(name)
                && kind_of(schema_of(name)) != "object";
            match (wanted, required) {
                (true, _) => {
                    let token = params.add(name, self.param(p, schema_of(name), required));
                    request.query.insert(name.into(), token);
                }
                (false, true) => return Err(format!("query:{name}")),
                (false, false) => left_out.push(name.to_string()),
            }
        }
        if let Some(p) = &mut paging {
            let mut number = |name: &str, default: u64| {
                params.add(
                    name,
                    NamedParam {
                        default: Some(default.into()),
                        ..param(ParamKind::Integer)
                    },
                )
            };
            if let Some(size) = p.page_size.as_ref().and_then(Value::as_u64) {
                p.page_size = Some(number("size", size).into());
            }
            p.max_pages = Some(number("pages", PAGES).into());
        }
        let query = NamedQuery {
            params: params.all,
            kind: QueryKind::Http,
            mode: if reads {
                QueryMode::Read
            } else {
                QueryMode::Write
            },
            request: Some(request),
            records,
            paging,
            ..Default::default()
        };
        Ok((query, left_out, first_page_only))
    }

    /// `/items/{id}` with each name as a parameter.
    fn path(
        &self,
        path: &str,
        declared: &BTreeMap<(&str, &str), &'a Value>,
        params: &mut Params,
    ) -> Result<String, Reason> {
        // `/#Action=X` names an operation of a signed protocol, not a path.
        if !crate::connectors::clean_path(path) {
            return Err("path".into());
        }
        let mut out = String::new();
        let mut tokens: BTreeMap<&str, String> = BTreeMap::new();
        let mut rest = path;
        while let Some(i) = rest.find('{') {
            let end = rest[i..].find('}').ok_or("path")?;
            let name = &rest[i + 1..i + end];
            // `{+name}` keeps its slashes, which a value of a request never does.
            if name.is_empty() || name.starts_with(['+', '/', '?', '#', '{']) {
                return Err("path".into());
            }
            out.push_str(&rest[..i]);
            if !tokens.contains_key(name) {
                let p = match declared.get(&("path", name)) {
                    Some(p) => self.param(p, self.param_schema(p), true),
                    None => param(ParamKind::Text),
                };
                tokens.insert(name, params.add(name, p));
            }
            out.push_str(&tokens[name]);
            rest = &rest[i + end + 1..];
        }
        out.push_str(rest);
        if params.all.len() > PARAMS_MAX {
            return Err("path".into());
        }
        Ok(out)
    }

    fn param_schema(&self, p: &'a Value) -> &'a Value {
        if self.v2 {
            return p;
        }
        let schema = p.get("schema").or_else(|| {
            let content = p["content"].as_object()?;
            content.values().next()?.get("schema")
        });
        schema.map_or(&NULL, |s| self.deref(s))
    }

    /// The only value a parameter takes.
    fn fixed(&self, p: &'a Value) -> Option<String> {
        let s = self.param_schema(p);
        match s["enum"].as_array().map(Vec::as_slice) {
            Some([one]) => one.as_str(),
            _ => s["default"].as_str().or_else(|| s["const"].as_str()),
        }
        .map(str::to_string)
    }

    fn param(&self, p: &Value, schema: &Value, required: bool) -> NamedParam {
        let text = p["description"].as_str().or(schema["description"].as_str());
        // A value the server defaults may be left out, even if the spec says required: sent,
        // Meilisearch's `csvDelimiter` refuses a JSON body.
        let defaulted = schema.get("default").is_some_and(|d| !d.is_null());
        NamedParam {
            optional: !required || defaulted,
            description: short(text.unwrap_or(""), 300),
            ..scalar(schema)
        }
    }

    fn body(
        &self,
        op: &'a Value,
        declared: &BTreeMap<(&str, &str), &'a Value>,
        reads: bool,
        params: &mut Params,
        request: &mut HttpRequest,
    ) -> Result<(), Reason> {
        let (schema, required) = if self.v2 {
            let fields: Vec<_> = declared
                .iter()
                .filter(|((place, _), _)| *place == "formData")
                .map(|((_, name), p)| (*name, *p, p["required"] == true))
                .collect();
            if !fields.is_empty() {
                return self.form(fields, reads, params, request);
            }
            let Some((_, p)) = declared.iter().find(|((place, _), _)| *place == "body") else {
                return Ok(());
            };
            (&p["schema"], p["required"] == true)
        } else {
            let Some(body) = op.get("requestBody").map(|b| self.deref(b)) else {
                return Ok(());
            };
            let required = body["required"] == true;
            let Some(content) = body["content"].as_object().filter(|c| !c.is_empty()) else {
                return Ok(());
            };
            const FORM: &str = "application/x-www-form-urlencoded";
            match content.iter().find(|(t, _)| t.contains("json")) {
                Some((_, c)) => (&c["schema"], required),
                // Any type is admitted: JSON is one.
                None if content.contains_key("*/*") => (&content["*/*"]["schema"], required),
                None if content.contains_key(FORM) => {
                    let schema = self.deref(&content[FORM]["schema"]);
                    let needed = self.required(schema, 0);
                    let fields = self.properties(schema, 0).into_iter();
                    let fields = fields.map(|(k, s)| (k, s, needed.contains(k))).collect();
                    return self.form(fields, reads, params, request);
                }
                None if !required => return Ok(()),
                None => {
                    let form = content.keys().any(|t| t.contains("form"));
                    let multipart = content.keys().any(|t| t.starts_with("multipart"));
                    let what = match (form, multipart && content.len() == 1) {
                        (true, true) => "file",
                        (true, false) => "form",
                        _ => "other",
                    };
                    return Err(format!("body:{what}"));
                }
            }
        };
        if reads {
            return if required {
                Err("body:on_get".into())
            } else {
                Ok(())
            };
        }
        // One parameter per property only when all are required: an absent one would be
        // sent as `null`, which a server may read as "erase".
        let schema = self.deref(schema);
        let props = self.properties(schema, 0);
        let needed: BTreeSet<&str> = self.required(schema, 0);
        let each = !props.is_empty()
            && props.keys().all(|k| needed.contains(k))
            && params.all.len() + props.len() <= PARAMS_MAX;
        if each {
            let mut body = Map::new();
            for (name, s) in props {
                let p = match kind_of(s) {
                    "object" | "array" | "boolean" | "" => param(ParamKind::Json),
                    _ => scalar(s),
                };
                let p = NamedParam {
                    description: short(s["description"].as_str().unwrap_or(""), 300),
                    ..p
                };
                body.insert(name.into(), params.add(name, p).into());
            }
            request.body = Some(Value::Object(body));
            return Ok(());
        }
        let list = |required: bool| {
            let names = props.keys().filter(|k| needed.contains(*k) == required);
            names.copied().collect::<Vec<_>>().join(", ")
        };
        let mut about = String::from("JSON body.");
        for (word, names) in [("Required", list(true)), ("Optional", list(false))] {
            if !names.is_empty() {
                about.push_str(&format!(" {word}: {names}."));
            }
        }
        let p = NamedParam {
            description: short(&about, 1000),
            optional: !required,
            ..param(ParamKind::Json)
        };
        request.body = Some(params.add("body", p).into());
        Ok(())
    }

    /// A form body, one parameter per field (D1285). An object or a list goes as JSON
    /// text, as services that take forms read it.
    fn form(
        &self,
        fields: Vec<(&'a str, &'a Value, bool)>,
        reads: bool,
        params: &mut Params,
        request: &mut HttpRequest,
    ) -> Result<(), Reason> {
        if reads {
            return Err("body:on_get".into());
        }
        if fields.is_empty() || params.all.len() + fields.len() > PARAMS_MAX {
            return Err("body:form".into());
        }
        for (name, field, required) in fields {
            // A Swagger 2 field carries its type itself, an OpenAPI 3 one in its schema.
            let s = field.get("schema").map_or(field, |s| self.deref(s));
            if kind_of(s) == "file" || s["format"] == "binary" {
                return Err("body:file".into());
            }
            let p = match kind_of(s) {
                "object" | "array" | "" => param(ParamKind::Json),
                _ => scalar(s),
            };
            let p = NamedParam {
                description: short(field["description"].as_str().unwrap_or(""), 300),
                optional: !required,
                ..p
            };
            request.form.insert(name.into(), params.add(name, p));
        }
        Ok(())
    }

    fn required(&self, schema: &'a Value, depth: usize) -> BTreeSet<&'a str> {
        let schema = self.deref(schema);
        let mut out: BTreeSet<&str> = BTreeSet::new();
        for part in all_of(schema, depth) {
            out.extend(self.required(part, depth + 1));
        }
        let own = schema["required"].as_array().into_iter().flatten();
        out.extend(own.filter_map(Value::as_str));
        out
    }

    fn answer(&self, op: &'a Value, reads: bool) -> Result<Answer<'a>, Reason> {
        let all = &op["responses"];
        let found = ["200", "201", "2XX", "default"]
            .iter()
            .find_map(|c| all.get(c));
        let Some(answer) = found.map(|a| self.deref(a)) else {
            return Ok(Answer::default());
        };
        let link = answer["headers"]
            .as_object()
            .is_some_and(|h| h.keys().any(|k| k.eq_ignore_ascii_case("link")));
        let (types, schema): (Vec<&str>, _) = if self.v2 {
            let from = op.get("produces").unwrap_or(&self.doc["produces"]);
            let types = from.as_array().into_iter().flatten();
            (
                types.filter_map(Value::as_str).collect(),
                answer.get("schema"),
            )
        } else {
            let content = answer["content"].as_object();
            let json = content
                .into_iter()
                .flatten()
                .find(|(t, _)| is_json(t))
                .and_then(|(_, c)| c.get("schema"));
            (
                content
                    .into_iter()
                    .flatten()
                    .map(|(t, _)| t.as_str())
                    .collect(),
                json,
            )
        };
        if reads && !types.is_empty() && !types.iter().any(|t| is_json(t)) {
            return Err("answer:not_json".into());
        }
        Ok(Answer { schema, link })
    }

    /// JSON pointer to the rows of an answer; `None` when it holds no list, or several
    /// and none stands out.
    fn list_in(&self, schema: &'a Value, path: &str) -> Option<String> {
        if self.is_list(schema) {
            return Some(String::new());
        }
        let props = self.properties(schema, 0);
        let direct = |props: &BTreeMap<&'a str, &'a Value>| -> Option<String> {
            let lists: Vec<&str> = props
                .iter()
                .filter(|(_, s)| self.is_list(s))
                .map(|(k, _)| *k)
                .collect();
            let last = path
                .rsplit('/')
                .find(|s| !s.contains('{') && !s.is_empty() && !VERBS.contains(s));
            let found = match lists.as_slice() {
                [] => None,
                [one] => Some(*one),
                many => LIST_NAMES
                    .iter()
                    .copied()
                    .chain(last)
                    .find(|n| many.contains(n)),
            };
            found.map(pointer)
        };
        // A single object often holds lists too (the labels of a ticket): its rows are
        // its own fields, unless the list has the name of one.
        let wraps = |k: &str| {
            LIST_NAMES.contains(&k.to_ascii_lowercase().as_str())
                || path
                    .rsplit('/')
                    .find(|s| !VERBS.contains(s))
                    .is_some_and(|s| s.eq_ignore_ascii_case(k))
        };
        let of_one = path.ends_with('}');
        if let Some(p) = direct(&props) {
            let name = p.trim_start_matches('/');
            if wraps(name) || !of_one && props.len() <= 8 {
                return Some(p);
            }
            return None;
        }
        for k in ["data", "result", "response", "_embedded"] {
            let Some(inner) = props.get(k) else { continue };
            let inner = self.properties(inner, 0);
            if let Some(p) = direct(&inner).filter(|_| !of_one && inner.len() <= 8) {
                return Some(format!("/{k}{p}"));
            }
        }
        None
    }

    /// How the service gives its next pages, and the URL parameters that do it.
    fn paging(
        &self,
        query: &[&str],
        schema_of: &dyn Fn(&str) -> &'a Value,
        answer: &'a Value,
        link: bool,
    ) -> Option<(QueryPaging, Vec<String>)> {
        let find = |names: &[&str]| {
            names.iter().find_map(|n| {
                let same = |q: &&&str| param_word(q) == *n;
                query.iter().find(same).map(|q| q.to_string())
            })
        };
        let size = find(&SIZE_NAMES).filter(|s| crate::connectors::rest::param_ok(s));
        let most = size
            .as_deref()
            .and_then(|s| schema_of(s)["maximum"].as_u64())
            .filter(|m| *m > 0);
        let mut out = QueryPaging {
            page_size: size
                .as_ref()
                .map(|_| PAGE_SIZE.min(most.unwrap_or(PAGE_SIZE)).into()),
            size_param: size.clone().unwrap_or_default(),
            ..Default::default()
        };
        let number = |n: &String| {
            let k = kind_of(schema_of(n));
            k == "integer" || k == "number" || k.is_empty()
        };
        let ok = |n: &String| crate::connectors::rest::param_ok(n);
        let from_one = |n: &String| {
            let s = schema_of(n);
            s["default"] == 1 || s["minimum"] == 1
        };
        // A count of rows never starts at 1: an `offset` from 1 numbers pages.
        let page = find(&PAGE_NAMES)
            .or_else(|| find(&PAGE_FROM_ONE_NAMES).filter(from_one))
            .or_else(|| find(&OFFSET_NAMES).filter(from_one))
            .filter(|n| ok(n) && number(n));
        let cursor = find(&CURSOR_NAMES).filter(ok);
        let offset = find(&OFFSET_NAMES).filter(|n| ok(n) && number(n));
        let mut used: Vec<String> = size.into_iter().collect();
        if link {
            out.paging = Paging::Link;
            return Some((out, used));
        }
        if let (Some(c), Some(next)) = (cursor, self.next_in(answer)) {
            out.paging = Paging::Cursor;
            out.cursor_param = c.clone();
            out.cursor_pointer = next;
            used.push(c);
            return Some((out, used));
        }
        // A service that counts its pages from 0 says so by the default or the minimum.
        let from_zero = |n: &String| {
            let s = schema_of(n);
            s["default"] == 0 || s["minimum"] == 0
        };
        if let Some(p) = page {
            out.paging = Paging::Page;
            out.first_page = from_zero(&p).then_some(0);
            out.page_param = p.clone();
            used.push(p);
            return Some((out, used));
        }
        if let Some(o) = offset.filter(|_| out.page_size.is_some()) {
            out.paging = Paging::Offset;
            out.page_param = o.clone();
            used.push(o);
            return Some((out, used));
        }
        None
    }

    /// Pointer to the cursor of the next page, at the top of an answer or one level down.
    fn next_in(&self, answer: &'a Value) -> Option<String> {
        let props = self.properties(answer, 0);
        let here = |props: &BTreeMap<&'a str, &'a Value>| {
            NEXT_NAMES.iter().find_map(|n| {
                let found = props.iter().find(|(k, s)| {
                    snake(k) == *n && matches!(kind_of(s), "string" | "integer" | "")
                });
                found.map(|(k, _)| pointer(k))
            })
        };
        here(&props).or_else(|| {
            props
                .iter()
                .filter(|(_, s)| !self.is_list(s))
                .find_map(|(k, s)| {
                    here(&self.properties(s, 0)).map(|p| format!("{}{p}", pointer(k)))
                })
        })
    }

    /// Signs of pages: a parameter that asks for them, or an answer that names the next.
    fn looks_paged(&self, query: &[&str], answer: &'a Value) -> bool {
        let asks = query.iter().any(|q| {
            let w = param_word(q);
            [&PAGE_NAMES[..], &OFFSET_NAMES[..], &CURSOR_NAMES[..]]
                .iter()
                .any(|names| names.contains(&w.as_str()))
        });
        asks || self.properties(answer, 0).keys().any(|k| {
            let w = snake(k);
            w.contains("next") || w == "links"
        })
    }
}

#[derive(Default)]
struct Answer<'a> {
    schema: Option<&'a Value>,
    /// It declares a `Link` header.
    link: bool,
}

/// The parts of an `allOf`. Bounded: a schema that names itself twice would double the
/// work at each level.
fn all_of(schema: &Value, depth: usize) -> impl Iterator<Item = &Value> {
    let most = match depth {
        0 => ALL_OF_MAX,
        1..=2 => 4,
        3..=4 => 2,
        5..=DEPTH_MAX => 1,
        _ => 0,
    };
    schema["allOf"].as_array().into_iter().flatten().take(most)
}

fn is_json(content_type: &str) -> bool {
    content_type.contains("json") || content_type.trim() == "*/*"
}

/// The type of a schema; OpenAPI 3.1 may write `["string", "null"]`.
fn kind_of(schema: &Value) -> &str {
    match &schema["type"] {
        Value::String(s) => s,
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null")
            .unwrap_or(""),
        _ if schema.get("properties").is_some() || schema.get("allOf").is_some() => "object",
        _ => "",
    }
}

fn param(kind: ParamKind) -> NamedParam {
    NamedParam {
        name: String::new(),
        kind,
        values: Vec::new(),
        optional: false,
        default: None,
        description: String::new(),
    }
}

fn scalar(schema: &Value) -> NamedParam {
    let values: Vec<String> = schema["enum"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| match v {
            Value::String(s) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        })
        .collect();
    if !values.is_empty() {
        return NamedParam {
            values,
            ..param(ParamKind::Choice)
        };
    }
    let format = schema["format"].as_str().unwrap_or("");
    match kind_of(schema) {
        "integer" => param(ParamKind::Integer),
        "number" => param(ParamKind::Number),
        "boolean" => NamedParam {
            values: vec!["true".into(), "false".into()],
            ..param(ParamKind::Choice)
        },
        "string" => param(match format {
            "date" => ParamKind::Date,
            "date-time" => ParamKind::Timestamp,
            "uuid" => ParamKind::Uuid,
            _ => ParamKind::Text,
        }),
        _ => param(ParamKind::Text),
    }
}

fn pointer(key: &str) -> String {
    format!("/{}", key.replace('~', "~0").replace('/', "~1"))
}

/// `page[number]` and `pageNumber` read `page_number`.
fn param_word(name: &str) -> String {
    snake(name)
}

/// A name of a query or a parameter: `listUserRepos` gives `list_user_repos`.
fn snake(s: &str) -> String {
    let mut out = String::new();
    let mut before = ' ';
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            let starts =
                c.is_ascii_uppercase() && (before.is_ascii_lowercase() || before.is_ascii_digit());
            if starts && !out.ends_with('_') {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('_') {
            out.push('_');
        }
        before = c;
    }
    let out = out.trim_matches('_');
    match out.starts_with(|c: char| c.is_ascii_lowercase()) {
        true => out.to_string(),
        false => format!("p_{out}").trim_end_matches('_').to_string(),
    }
}

/// `s` cut to `max` bytes, then numbered until nothing has that name.
fn unique(taken: &mut BTreeSet<String>, s: &str, max: usize) -> String {
    let base: String = s.chars().take(max).collect();
    let mut out = base.clone();
    let mut n = 2;
    while !taken.insert(out.clone()) {
        let end = format!("_{n}");
        let head: String = base.chars().take(max - end.len()).collect();
        out = format!("{head}{end}");
        n += 1;
    }
    out
}

/// A display name nothing else has.
fn named(taken: &mut BTreeSet<String>, name: &str, key: &str) -> String {
    let name = short(name, 150);
    let name = if name.is_empty() { key.into() } else { name };
    if taken.insert(name.clone()) {
        return name;
    }
    let out = format!("{name} ({key})");
    taken.insert(out.clone());
    out
}

/// The first paragraph, on one line, cut at `max` characters.
fn short(s: &str, max: usize) -> String {
    let first = s.trim().split("\n\n").next().unwrap_or("");
    let line = first.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let cut: String = line.chars().take(max - 1).collect();
    format!("{}…", cut.trim_end())
}

/// One level of a folder.
fn folder_part(s: &str) -> String {
    short(&s.replace('/', " ").replace(char::is_control, " "), 60)
}

#[cfg(test)]
mod tests;
