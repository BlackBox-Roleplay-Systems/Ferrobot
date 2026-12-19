//! What the grid shows anyone, without a login: `get_grid_info` (XML) and `json_grid_info`, the
//! Hypergrid `/helo` handshake, and the gatekeeper's `link_region` / `get_region` XML-RPC, as
//! OpenSim's GridInfoServerInConnector, HeloServerConnector and GatekeeperServerConnector answer
//! them. For ferro-probe's grid survey.

use crate::http::Response;
use crate::{Shared, xmlrpc};
use ferro_llsd::{Llsd, Map};
use std::sync::Arc;
use uuid::Uuid;

/// The first region's id, as the gatekeeper gives it.
pub const REGION_ID: Uuid = Uuid::from_u128(0x2e61_0000);

pub(crate) fn region_id(index: usize) -> Uuid {
    Uuid::from_u128(0x2e61_0000 + index as u128)
}

/// The grid info fields: the configured ones, with `login` and `gatekeeper` filled in from the
/// grid's address unless the configuration names them.
pub fn grid_info(shared: &Shared) -> Vec<(String, String)> {
    let mut info = shared.cfg.grid_info.clone();
    let base = format!("http://{}/", shared.http_addr);
    for (key, value) in [
        ("login", format!("{base}login.cgi")),
        ("gatekeeper", base.clone()),
    ] {
        if !info.iter().any(|(k, _)| k == key) {
            info.push((key.into(), value));
        }
    }
    info
}

/// GET /get_grid_info: `<gridinfo><key>value</key>…</gridinfo>`.
pub fn get_grid_info(shared: &Shared) -> Response {
    let mut out = String::from("<?xml version=\"1.0\"?>\n<gridinfo>\n");
    for (k, v) in grid_info(shared) {
        out.push_str(&format!("<{k}>"));
        ferro_llsd::xml::escape(&v, &mut out);
        out.push_str(&format!("</{k}>\n"));
    }
    out.push_str("</gridinfo>\n");
    Response::new(200, "text/xml", out)
}

/// GET /json_grid_info: the same fields as a JSON object.
pub fn json_grid_info(shared: &Shared) -> Response {
    let mut out = String::from("{");
    for (i, (k, v)) in grid_info(shared).iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&format!("{}:{}", json_string(k), json_string(v)));
    }
    out.push('}');
    Response::new(200, "application/json", out)
}

fn json_string(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// GET or HEAD /helo: what services the grid runs, in `X-Handlers-Provided`.
pub fn helo() -> Response {
    let mut r = Response::status(200);
    r.headers
        .push(("X-Handlers-Provided".into(), "opensim-robust".into()));
    r
}

/// POST / : the gatekeeper's XML-RPC.
pub fn gatekeeper(shared: &Arc<Shared>, body: &[u8]) -> Response {
    let Some((method, p)) = xmlrpc::parse_call(body) else {
        return Response::status(400);
    };
    shared.state().gatekeeper_calls.push(method.clone());
    let mut r = Map::new();
    let text = |s: String| Llsd::String(s);
    match method.as_str() {
        // GatekeeperService.LinkRegion: "" or a region's name; an unknown name fails
        "link_region" => {
            let name = p["region_name"].as_str();
            let index = shared
                .regions
                .iter()
                .position(|region| name.is_empty() || name.eq_ignore_ascii_case(&region.name));
            let Some(index) = index else {
                r.insert("result".into(), text("False".into()));
                r.insert("message".into(), text("region not found".into()));
                return Response::new(200, "text/xml", xmlrpc::response(&Llsd::Map(r)));
            };
            let region = &shared.regions[index];
            r.insert("result".into(), text("True".into()));
            r.insert("uuid".into(), text(region_id(index).to_string()));
            r.insert("handle".into(), text(region.handle().to_string()));
            r.insert("region_image".into(), text(String::new()));
            r.insert("external_name".into(), text(region.name.clone()));
            r.insert("size_x".into(), text("256".into()));
            r.insert("size_y".into(), text("256".into()));
        }
        "get_region" => {
            let id = p["region_uuid"].as_str();
            let index = shared
                .regions
                .iter()
                .enumerate()
                .position(|(index, _)| region_id(index).to_string() == id);
            let Some(index) = index else {
                r.insert("result".into(), text("False".into()));
                r.insert("message".into(), text("region not found".into()));
                return Response::new(200, "text/xml", xmlrpc::response(&Llsd::Map(r)));
            };
            let region = &shared.regions[index];
            r.insert("result".into(), text("True".into()));
            r.insert("uuid".into(), text(region_id(index).to_string()));
            r.insert("x".into(), text(region.x.to_string()));
            r.insert("y".into(), text(region.y.to_string()));
            r.insert("size_x".into(), text("256".into()));
            r.insert("size_y".into(), text("256".into()));
            r.insert("region_name".into(), text(region.name.clone()));
            r.insert("hostname".into(), text(region.addr.ip().to_string()));
            r.insert(
                "http_port".into(),
                text(shared.http_addr.port().to_string()),
            );
            r.insert("internal_port".into(), text(region.addr.port().to_string()));
            r.insert(
                "server_uri".into(),
                text(format!("http://{}/", shared.http_addr)),
            );
        }
        _ => return Response::status(404),
    }
    Response::new(200, "text/xml", xmlrpc::response(&Llsd::Map(r)))
}
