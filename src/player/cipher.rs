//! Descifrado nativo de `signatureCipher` y parámetro `n` a partir del `base.js` de YouTube,
//! usando QuickJS embebido (`rquickjs`) para el `base.js` moderno ofuscado, con fallback al
//! parser estático clásico (`Reverse`/`Splice`/`Swap`).

use std::collections::HashMap;
use std::sync::{mpsc, Arc, OnceLock};

use tokio::sync::Mutex;
use url::form_urlencoded;

use crate::error::PlayerError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CipherOp {
    Reverse,
    Splice(usize),
    Swap(usize),
}

enum JsCmd {
    Sig(String, mpsc::Sender<Option<String>>),
    N(String, mpsc::Sender<Option<String>>),
}

#[derive(Clone)]
pub struct JsCipher {
    tx: mpsc::Sender<JsCmd>,
}

impl std::fmt::Debug for JsCipher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("JsCipher(..)")
    }
}

impl JsCipher {
    /// Evalúa `base.js` instrumentado en un hilo dedicado de QuickJS.
    pub fn from_base_js(js: &str) -> Option<Self> {
        let instrumented = instrument_base_js(js)?;
        let (ready_tx, ready_rx) = mpsc::channel::<Option<mpsc::Sender<JsCmd>>>();

        std::thread::Builder::new()
            .name("eigen-quickjs".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let Ok(rt) = rquickjs::Runtime::new() else {
                    let _ = ready_tx.send(None);
                    return;
                };
                rt.set_max_stack_size(4 * 1024 * 1024);
                let Ok(ctx) = rquickjs::Context::full(&rt) else {
                    let _ = ready_tx.send(None);
                    return;
                };
                let ok = ctx.with(|ctx| ctx.eval::<(), _>(instrumented.as_str()).is_ok());
                if !ok {
                    let _ = ready_tx.send(None);
                    return;
                }
                let (cmd_tx, cmd_rx) = mpsc::channel::<JsCmd>();
                if ready_tx.send(Some(cmd_tx)).is_err() {
                    return;
                }
                while let Ok(cmd) = cmd_rx.recv() {
                    match cmd {
                        JsCmd::Sig(input, reply) => {
                            let res = ctx.with(|ctx| {
                                let f: rquickjs::Function = ctx.globals().get("__yt_sig").ok()?;
                                f.call::<_, String>((input,)).ok()
                            });
                            let _ = reply.send(res);
                        }
                        JsCmd::N(input, reply) => {
                            let res = ctx.with(|ctx| {
                                let f: rquickjs::Function = ctx.globals().get("__yt_n").ok()?;
                                f.call::<_, String>((input,)).ok()
                            });
                            let _ = reply.send(res);
                        }
                    }
                }
            })
            .ok()?;

        let tx = ready_rx.recv().ok()??;
        Some(Self { tx })
    }

    pub fn decipher_sig(&self, sig: &str) -> Option<String> {
        let (tx, rx) = mpsc::channel();
        self.tx.send(JsCmd::Sig(sig.to_string(), tx)).ok()?;
        rx.recv().ok()?
    }

    pub fn decipher_n(&self, n: &str) -> Option<String> {
        let (tx, rx) = mpsc::channel();
        self.tx.send(JsCmd::N(n.to_string(), tx)).ok()?;
        rx.recv().ok()?
    }
}

#[derive(Debug, Clone)]
pub struct PlayerCipher {
    pub sts: Option<String>,
    pub ops: Vec<CipherOp>,
    pub js: Option<Arc<JsCipher>>,
}

impl PlayerCipher {
    pub fn decipher(&self, sig: &str) -> String {
        if let Some(ref js) = self.js {
            if let Some(out) = js.decipher_sig(sig) {
                return out;
            }
        }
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

    pub fn decipher_n(&self, n: &str) -> Option<String> {
        self.js.as_ref()?.decipher_n(n)
    }
}

/// Reemplaza el parámetro `n` de una URL de `googlevideo.com` usando `PlayerCipher`, si aplica.
pub fn apply_n_param(url: &str, cipher: &PlayerCipher) -> String {
    let Ok(mut parsed) = url::Url::parse(url) else {
        return url.to_string();
    };
    let n_orig = parsed
        .query_pairs()
        .find(|(k, _)| k == "n")
        .map(|(_, v)| v.into_owned());
    let Some(n_orig) = n_orig else {
        return url.to_string();
    };
    let Some(n_new) = cipher.decipher_n(&n_orig) else {
        return url.to_string();
    };
    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(k, v)| {
            if k == "n" {
                (k.into_owned(), n_new.clone())
            } else {
                (k.into_owned(), v.into_owned())
            }
        })
        .collect();
    parsed.query_pairs_mut().clear().extend_pairs(pairs);
    parsed.to_string()
}

/// Desempaqueta `s=...&sp=...&url=...` de `signatureCipher` aplicando `PlayerCipher` y parámetro `n`.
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
    Ok(apply_n_param(parsed.as_ref(), cipher))
}

static CIPHER_CACHE: OnceLock<Mutex<Option<PlayerCipher>>> = OnceLock::new();

pub async fn cached_player_cipher(http: &reqwest::Client) -> Option<PlayerCipher> {
    let lock = CIPHER_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().await;
    if let Some(c) = guard.as_ref() {
        return Some(c.clone());
    }
    let fetched = fetch_player_cipher(http).await?;
    *guard = Some(fetched.clone());
    Some(fetched)
}

pub async fn invalidate_cached_cipher() {
    if let Some(lock) = CIPHER_CACHE.get() {
        let mut guard = lock.lock().await;
        *guard = None;
    }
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
    if let Some(js_cipher) = JsCipher::from_base_js(&js) {
        return Some(PlayerCipher {
            sts,
            ops: Vec::new(),
            js: Some(Arc::new(js_cipher)),
        });
    }
    let ops = parse_ops_from_base_js(&js)?;
    Some(PlayerCipher {
        sts,
        ops,
        js: None,
    })
}

fn instrument_base_js(js: &str) -> Option<String> {
    let sig_hook = extract_sig_hook(js)?;
    let n_hook = extract_n_hook(js).unwrap_or_default();

    let marker = "})(_yt_player);";
    let idx = js.rfind(marker)?;

    let stubs = concat!(
        "var window=globalThis,self=globalThis,",
        "document={createElement:function(){return{};},getElementsByTagName:function(){return[];},currentScript:null},",
        "navigator={userAgent:\"Mozilla/5.0\"},",
        "location={href:\"https://www.youtube.com/\",hostname:\"www.youtube.com\",protocol:\"https:\"},",
        "XMLHttpRequest=function(){},setTimeout=function(){return 0;},clearTimeout=function(){};\n"
    );

    let mut out = String::with_capacity(stubs.len() + js.len() + sig_hook.len() + n_hook.len() + 16);
    out.push_str(stubs);
    let body = js[..idx].replacen("var window=this;", "var window=globalThis;", 1);
    out.push_str(&body);
    out.push(';');
    out.push_str(&sig_hook);
    out.push_str(&n_hook);
    out.push_str(&js[idx..]);
    Some(out)
}

/// Extrae el hook `__yt_sig` a partir de `set("alr","yes");c&&(c=EXPR1,obj[...](b,EXPR2))`.
fn extract_sig_hook(js: &str) -> Option<String> {
    for pat in [".set(\"alr\",\"yes\");", ".set('alr','yes');"] {
        let mut search_from = 0usize;
        while let Some(rel) = js[search_from..].find(pat) {
            let alr_pos = search_from + rel;
            search_from = alr_pos + pat.len();

            let after = &js[alr_pos + pat.len()..];
            let win = &after[..after.len().min(320)];
            let Some(and_pos) = win.find("&&(") else {
                continue;
            };
            let var_start = win[..and_pos]
                .rfind(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '$')
                .map(|i| i + 1)
                .unwrap_or(0);
            let var_name = win[var_start..and_pos].trim();
            if var_name.is_empty() {
                continue;
            }

            let assign_prefix = format!("{var_name}=");
            let rest = &win[and_pos + 3..];
            let Some(expr1_start) = rest.find(&assign_prefix).map(|i| i + assign_prefix.len()) else {
                continue;
            };
            let Some((expr1, after_expr1)) = split_top_level(&rest[expr1_start..], ',') else {
                continue;
            };

            let Some(lparen) = after_expr1.find('(') else {
                continue;
            };
            let args_part = &after_expr1[lparen + 1..];
            let Some((_, after_param)) = split_top_level(args_part, ',') else {
                continue;
            };
            let Some((expr2, _)) = split_top_level(after_param, ')') else {
                continue;
            };

            return Some(format!(
                "globalThis.__yt_sig=function({var_name}){{{var_name}={expr1};var _r={expr2};try{{return decodeURIComponent(_r);}}catch(e){{return _r;}}}};"
            ));
        }
    }
    None
}

/// Extrae el hook `__yt_n` a partir de la función `FN=function(a,b,c,d){var e=b^a;if(COND)a:{var f=c[ARR[e^K]](...);...try{...}catch(...){...break a}...}`.
fn extract_n_hook(js: &str) -> Option<String> {
    let mut search_from = 0usize;
    while let Some(rel) = js[search_from..].find("=function(a,b,c") {
        let abs = search_from + rel;
        search_from = abs + 15;

        let fn_start = js[..abs]
            .rfind(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '$')
            .map(|i| i + 1)
            .unwrap_or(0);
        let fn_name = &js[fn_start..abs];
        if fn_name.is_empty() {
            continue;
        }

        let body_slice = &js[abs..js.len().min(abs + 1800)];
        if !body_slice.contains("break a}") || !body_slice.contains("try{") {
            continue;
        }
        let Some(var_xor_pos) = body_slice.find("=b^a;") else {
            continue;
        };
        let e_var = body_slice[..var_xor_pos]
            .rsplit(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_' && ch != '$')
            .next()
            .unwrap_or("e");
        let after_xor = &body_slice[var_xor_pos + 5..];
        if !after_xor.starts_with("if(") {
            continue;
        }
        let Some((cond, after_cond)) = split_top_level(&after_xor[3..], ')') else {
            continue;
        };
        let split_pat = format!("{e_var}^");
        let Some(arr_open) = after_cond.find('[') else {
            continue;
        };
        let Some(k_pos) = after_cond[arr_open + 1..].find(&split_pat) else {
            continue;
        };
        let arr_name = after_cond[arr_open + 1..arr_open + 1 + k_pos]
            .trim_end_matches('[')
            .trim();
        let k_digits: String = after_cond[arr_open + 1 + k_pos + split_pat.len()..]
            .chars()
            .take_while(|ch| ch.is_ascii_digit())
            .collect();
        if arr_name.is_empty() || k_digits.is_empty() {
            continue;
        }

        return Some(format!(
            "globalThis.__yt_n=function(_n){{var _si={arr_name}.indexOf(\"split\");if(_si<0)return _n;var _et={k_digits}^_si;for(var a=0;a<64;a++){{if({cond}){{var _r={fn_name}(a,_et^a,_n);if(typeof _r===\"string\")return _r;}}}}return _n;}};"
        ));
    }
    None
}

fn split_top_level(s: &str, delim: char) -> Option<(&str, &str)> {
    let mut depth = 0i32;
    let mut in_str: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
        if let Some(q) = in_str {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                in_str = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_str = Some(ch),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                if depth == 0 && ch == delim {
                    return Some((&s[..idx], &s[idx + ch.len_utf8()..]));
                }
                depth -= 1;
            }
            _ if ch == delim && depth == 0 => {
                return Some((&s[..idx], &s[idx + ch.len_utf8()..]));
            }
            _ => {}
        }
    }
    None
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
            js: None,
        };
        assert_eq!(cipher.decipher("abcdef"), "edabc");
    }

    #[test]
    fn unpacks_signature_cipher_query() {
        let cipher = PlayerCipher {
            sts: None,
            ops: vec![CipherOp::Reverse],
            js: None,
        };
        let url = unpack_signature_cipher(
            "s=12345&sp=sig&url=https%3A%2F%2Frr1.googlevideo.com%2Fvideoplayback%3Fitag%3D140",
            &cipher,
        )
        .unwrap();
        assert!(url.contains("itag=140"));
        assert!(url.contains("sig=54321"));
    }

    #[test]
    fn extracts_sig_and_n_hooks_from_synthetic_js() {
        let sig_js = r#"x.set("alr","yes");c&&(c=decodeURIComponent(c),ab[cd](b,xyz(c)));"#;
        let sig_hook = extract_sig_hook(sig_js).expect("sig hook");
        assert!(sig_hook.contains("globalThis.__yt_sig=function(c)"));
        assert!(sig_hook.contains("xyz(c)"));

        let n_js = r#"abc=function(a,b,c){var e=b^a;if(a<10)a:{var f=c[tbl[e^42]](0);try{return f}catch(z){break a}}return c};"#;
        let n_hook = extract_n_hook(n_js).expect("n hook");
        assert!(n_hook.contains("globalThis.__yt_n=function(_n)"));
        assert!(n_hook.contains("tbl.indexOf(\"split\")"));
        assert!(n_hook.contains("42^_si"));
    }

    #[test]
    fn apply_n_param_preserves_url_when_no_js_cipher() {
        let cipher = PlayerCipher {
            sts: None,
            ops: vec![CipherOp::Reverse],
            js: None,
        };
        let url = "https://rr1.googlevideo.com/videoplayback?itag=140&n=abc123";
        assert_eq!(apply_n_param(url, &cipher), url);
    }

    #[test]
    fn js_cipher_parses_real_base_js_if_present() {
        let Ok(js) = std::fs::read_to_string("/tmp/base.js") else {
            return;
        };
        let jc = JsCipher::from_base_js(&js).expect("JsCipher::from_base_js");
        let sig_out = jc
            .decipher_sig("==gttgX=X7TQ008F94M--ybrq6g1rWMXsuh0Hu2JixAxkaa0DQICgzQ1UEPyLyzBmybrBAJbbzhJyZxKMIapTt4Orjs7sAEgIQRwYJ2s0EA")
            .expect("decipher_sig");
        assert_eq!(
            sig_out,
            "AE0s2JYwRQIgEAs7sjrO4tTpaIMKxZyJhzbbJABrbymBzyLyPEU1QzgCIQD0aakxAxiJ2uH0husXMWr1g6qrby--M49F800QT7XtXg=="
        );
        let n_out = jc.decipher_n("CjvmxPnUKKMMBz2Y").expect("decipher_n");
        assert_eq!(n_out, "KMFaLqBPe3_YWw");
        assert_eq!(
            sig_out,
            "AE0s2JYwRQIgEAs7sjrO4tTpaIMKxZyJhzbbJABrbymBzyLyPEU1QzgCIQD0aakxAxiJ2uH0husXMWr1g6qrby--M49F800QT7XtXg=="
        );
    }
}
