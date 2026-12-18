//! Descifrado nativo de `signatureCipher` a partir del `base.js` de YouTube,
//! sin motor JavaScript embebido.

use std::collections::HashMap;
use std::sync::OnceLock;

use tokio::sync::Mutex;
use url::form_urlencoded;

use crate::error::PlayerError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CipherOp {
    Reverse,
    Splice(usize),
    Swap(usize),
}

#[derive(Debug, Clone)]
pub struct PlayerCipher {
    pub sts: Option<String>,
    pub ops: Vec<CipherOp>,
}

impl PlayerCipher {
    pub fn decipher(&self, sig: &str) -> String {
        let mut chars: Vec<char> = sig.chars().collect();
        for op in &self.ops {
            match *op {
                CipherOp::Reverse => chars.reverse(),
                CipherOp::Splice(n) => {
                    if n < chars.len() {
                        chars.drain(0..n);
                    } else {
                        chars.clear();
                    }
                }
                CipherOp::Swap(n) => {
                    if !chars.is_empty() {
                        let idx = n % chars.len();
                        chars.swap(0, idx);
                    }
                }
            }
        }
        chars.into_iter().collect()
    }
}

/// Desempaqueta `s=...&sp=...&url=...` de `signatureCipher` aplicando `PlayerCipher`.
pub fn unpack_signature_cipher(raw: &str, cipher: &PlayerCipher) -> Result<String, PlayerError> {
    let mut s: Option<String> = None;
    let mut sp = "signature".to_string();
    let mut base_url: Option<String> = None;

    for (k, v) in form_urlencoded::parse(raw.as_bytes()) {
        match k.as_ref() {
            "s" => s = Some(v.into_owned()),
            "sp" => sp = v.into_owned(),
            "url" => base_url = Some(v.into_owned()),
            _ => {}
        }
    }

    let sig = s.ok_or(PlayerError::SignatureCipherRequired)?;
    let url = base_url.ok_or(PlayerError::SignatureCipherRequired)?;
    let deciphered = cipher.decipher(&sig);

    let mut parsed =
        url::Url::parse(&url).map_err(|_| PlayerError::SignatureCipherRequired)?;
    parsed.query_pairs_mut().append_pair(&sp, &deciphered);
    Ok(parsed.to_string())
}

pub async fn cached_player_cipher(http: &reqwest::Client) -> Option<PlayerCipher> {
    static CACHE: OnceLock<Mutex<Option<PlayerCipher>>> = OnceLock::new();
    let lock = CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().await;
    if let Some(c) = guard.as_ref() {
        return Some(c.clone());
    }
    let fetched = fetch_player_cipher(http).await?;
    *guard = Some(fetched.clone());
    Some(fetched)
}

async fn fetch_player_cipher(http: &reqwest::Client) -> Option<PlayerCipher> {
    let html = http
        .get("https://www.youtube.com/iframe_api")
        .send()
        .await
        .ok()?
        .text()
        .await
        .ok()?;
    let player_id = extract_between(&html, "player\\/", "\\/")
        .or_else(|| extract_between(&html, "/s/player/", "/"))?;

    let js_url = format!(
        "https://www.youtube.com/s/player/{player_id}/player_ias.vflset/en_US/base.js"
    );
    let js = http.get(&js_url).send().await.ok()?.text().await.ok()?;
    let sts = extract_sts(&js);
    let ops = parse_ops_from_base_js(&js)?;
    Some(PlayerCipher { sts, ops })
}

fn extract_sts(js: &str) -> Option<String> {
    let idx = js.find("signatureTimestamp:")?;
    let rest = &js[idx + "signatureTimestamp:".len()..];
    let digits: String = rest
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    (!digits.is_empty()).then_some(digits)
}

fn extract_between<'a>(haystack: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = haystack.find(start)? + start.len();
    let rest = &haystack[i..];
    let j = rest.find(end)?;
    Some(&rest[..j])
}

/// Extrae la secuencia de operaciones `Reverse` / `Splice` / `Swap` del `base.js`.
pub fn parse_ops_from_base_js(js: &str) -> Option<Vec<CipherOp>> {
    // Buscamos el cuerpo de la función que contiene `=a.split("")` y `return a.join("")`
    let split_marker = ".split(\"\")";
    let mut search_from = 0usize;
    let mut fn_body: Option<&str> = None;
    let mut arg_name = "a";

    while let Some(pos) = js[search_from..].find(split_marker) {
        let abs = search_from + pos;
        let prefix_start = abs.saturating_sub(120);
        let prefix = &js[prefix_start..abs];
        if let Some(brace) = prefix.rfind("=function(") {
            let after_fn = &prefix[brace + "=function(".len()..];
            if let Some(rparen) = after_fn.find(')') {
                let param = after_fn[..rparen].trim();
                let body_start = prefix_start + brace + "=function(".len() + rparen + 1;
                if let Some(end_rel) = js[body_start..].find(".join(\"\")}") {
                    let body = &js[body_start..body_start + end_rel];
                    if body.contains(';') {
                        arg_name = param;
                        fn_body = Some(body);
                        break;
                    }
                }
            }
        }
        search_from = abs + split_marker.len();
    }

    let body = fn_body?;
    let stmts: Vec<&str> = body.split(';').map(str::trim).collect();
    let mut helper_obj_name: Option<&str> = None;
    let mut calls: Vec<(&str, usize)> = Vec::new();

    for stmt in stmts {
        if stmt.contains(".split(") || stmt.starts_with("return ") || stmt.is_empty() {
            continue;
        }
        // Formato: OBJ.METHOD(a, 12) o OBJ["METHOD"](a, 12)
        if let Some(dot) = stmt.find('.') {
            let obj = &stmt[..dot];
            let rest = &stmt[dot + 1..];
            if let Some(lp) = rest.find('(') {
                let method = &rest[..lp];
                let args = rest[lp + 1..].trim_end_matches(')');
                let mut parts = args.split(',');
                let first = parts.next().map(str::trim).unwrap_or("");
                let num: usize = parts
                    .next()
                    .and_then(|s| s.trim().parse().ok())
                    .unwrap_or(0);
                if first == arg_name {
                    helper_obj_name.get_or_insert(obj);
                    if helper_obj_name == Some(obj) {
                        calls.push((method, num));
                    }
                }
            }
        }
    }

    let obj_name = helper_obj_name?;
    let obj_marker = format!("var {obj_name}={{");
    let obj_start = js.find(&obj_marker)? + obj_marker.len();
    let obj_end = js[obj_start..].find("};")?;
    let obj_body = &js[obj_start..obj_start + obj_end];

    let mut method_map: HashMap<&str, CipherOpKind> = HashMap::new();
    for entry in obj_body.split("},") {
        let Some(colon) = entry.find(':') else {
            continue;
        };
        let name = entry[..colon].trim();
        let def = &entry[colon + 1..];
        if def.contains(".reverse()") {
            method_map.insert(name, CipherOpKind::Reverse);
        } else if def.contains(".splice(") {
            method_map.insert(name, CipherOpKind::Splice);
        } else if def.contains("%") {
            method_map.insert(name, CipherOpKind::Swap);
        }
    }

    let mut ops = Vec::with_capacity(calls.len());
    for (method, arg) in calls {
        match method_map.get(method)? {
            CipherOpKind::Reverse => ops.push(CipherOp::Reverse),
            CipherOpKind::Splice => ops.push(CipherOp::Splice(arg)),
            CipherOpKind::Swap => ops.push(CipherOp::Swap(arg)),
        }
    }
    (!ops.is_empty()).then_some(ops)
}

#[derive(Clone, Copy)]
enum CipherOpKind {
    Reverse,
    Splice,
    Swap,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_helper_object_and_deciphers_signature() {
        let fake_js = r#"
            var signatureTimestamp:19999;
            var Ab={cD:function(a){a.reverse()},eF:function(a,b){a.splice(0,b)},gH:function(a,b){var c=a[0];a[0]=a[b%a.length];a[b%a.length]=c}};
            var dec=function(a){a=a.split("");Ab.gH(a,2);Ab.cD(a,1);Ab.eF(a,1);return a.join("")};
        "#;
        let ops = parse_ops_from_base_js(fake_js).expect("ops");
        assert_eq!(
            ops,
            vec![CipherOp::Swap(2), CipherOp::Reverse, CipherOp::Splice(1)]
        );
        let cipher = PlayerCipher {
            sts: Some("19999".into()),
            ops,
        };
        assert_eq!(cipher.decipher("abcdef"), "edabc");
    }

    #[test]
    fn unpacks_signature_cipher_query() {
        let cipher = PlayerCipher {
            sts: None,
            ops: vec![CipherOp::Reverse],
        };
        let url = unpack_signature_cipher(
            "s=12345&sp=sig&url=https%3A%2F%2Frr1.googlevideo.com%2Fvideoplayback%3Fitag%3D140",
            &cipher,
        )
        .unwrap();
        assert!(url.contains("itag=140"));
        assert!(url.contains("sig=54321"));
    }
}
