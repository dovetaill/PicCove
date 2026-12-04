mod albums;
mod media;
mod security;
mod smart;
mod smoke;

use super::process;
use anyhow::{ensure, Context, Result};
use reqwest::{
    blocking::{multipart, Client, RequestBuilder, Response},
    header, Method,
};
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeMap, env, process::Command, time::Duration};
use url::Url;
use uuid::Uuid;

struct Site {
    base: String,
    origin: String,
    client: Client,
    password: String,
}

fn loopback(value: &str) -> Result<String> {
    let url = Url::parse(value)?;
    ensure!(
        value.starts_with("http://127.0.0.1:")
            && url.host_str() == Some("127.0.0.1")
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
            && value
                .trim_end_matches('/')
                .rsplit_once(':')
                .and_then(|(_, p)| p.parse::<u16>().ok())
                .is_some(),
        "PICCOVE_TEST_URL 须为 http://127.0.0.1:端口"
    );
    Ok(url.origin().ascii_serialization())
}

struct Db(Url);
impl Db {
    fn new(value: &str) -> Result<Self> {
        let db = Url::parse(value)?;
        ensure!(
            matches!(db.scheme(), "postgresql" | "postgres")
                && db.host_str() == Some("127.0.0.1")
                && db.path().starts_with("/piccove_ux_")
                && !db.path()[1..].contains('/')
                && db.query().is_none()
                && db.fragment().is_none(),
            "仅允许 127.0.0.1 上的 piccove_ux_* 测试库"
        );
        Ok(Self(db))
    }
    fn sql(&self, sql: &str) -> Result<String> {
        // Pass the verified connection fields separately. libpq options cannot redirect this connection.
        let db = &self.0;
        let mut cmd = Command::new("psql");
        cmd.env_clear()
            .env("PATH", env::var_os("PATH").unwrap_or_default())
            .env("PGHOST", "127.0.0.1")
            .env("PGPORT", db.port().unwrap_or(5432).to_string())
            .env("PGDATABASE", &db.path()[1..])
            .env(
                "PGUSER",
                percent_encoding::percent_decode_str(db.username())
                    .decode_utf8()?
                    .as_ref(),
            )
            .env(
                "PGPASSWORD",
                percent_encoding::percent_decode_str(db.password().unwrap_or(""))
                    .decode_utf8()?
                    .as_ref(),
            )
            .env("PGCONNECT_TIMEOUT", "5")
            .env("PGCLIENTENCODING", "UTF8")
            .args(["-X", "-qAt", "-v", "ON_ERROR_STOP=1", "-c", sql]);
        Ok(process::capture(&mut cmd)?.trim().into())
    }
}

pub fn run(contracts: bool) -> Result<()> {
    ensure!(
        unsafe { libc::geteuid() } != 0,
        "HTTP 测试必须使用非 root 用户"
    );
    let base = loopback(&env::var("PICCOVE_TEST_URL")?)?;
    let db = if contracts {
        Some(Db::new(&env::var("PICCOVE_TEST_DATABASE_URL")?)?)
    } else {
        None
    };
    let site = Site {
        origin: env::var("PICCOVE_TEST_ORIGIN").unwrap_or_else(|_| base.clone()),
        base,
        password: env::var("PICCOVE_TEST_ADMIN_PASSWORD")?,
        client: Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()?,
    };
    if let Some(db) = db {
        let admin = site.user();
        let admin_info = admin.login("admin", &site.password, 200)?;
        let name = format!("ux_{}", &Uuid::new_v4().simple().to_string()[..12]);
        let (alice, owner) = site.account(&admin, &name)?;
        let (bob, bob_id) = site.account(&admin, &format!("{name}_b"))?;
        albums::contracts(&site, &db, &alice, &bob, &owner)?;
        media::contracts(&site, &db, &admin, &alice, &bob)?;
        security::shares(&site, &db, &alice)?;
        smart::contracts(&site, &db, &admin, &alice, &bob)?;
        security::accounts(
            &site,
            &db,
            &admin,
            &alice,
            &bob,
            &name,
            &owner,
            &bob_id,
            field(&admin_info, "id")?,
        )?;
        println!("PostgreSQL HTTP 契约测试通过");
    } else {
        smoke::contracts(&site)?;
    }
    Ok(())
}

struct User<'a> {
    site: &'a Site,
    cookies: RefCell<BTreeMap<(String, String), String>>,
}
impl Site {
    fn user(&self) -> User<'_> {
        User {
            site: self,
            cookies: RefCell::new(BTreeMap::new()),
        }
    }
    fn account<'a>(&'a self, admin: &User, name: &str) -> Result<(User<'a>, String)> {
        admin.send(
            "POST",
            "/admin/users",
            json!({"username":name,"password":self.password}),
            201,
        )?;
        let who = self.user();
        let id = uuid(&who.login(name, &self.password, 200)?)?;
        Ok((who, id))
    }
}
fn field<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key]
        .as_str()
        .with_context(|| format!("响应缺少字符串 {key}"))
}
fn uuid(v: &Value) -> Result<String> {
    Ok(Uuid::parse_str(field(v, "id")?)?.to_string())
}
fn path(v: &Value) -> Result<String> {
    Ok(Url::parse(field(v, "url")?)?.path().to_owned())
}
fn items(v: &Value) -> Result<&Vec<Value>> {
    v["items"].as_array().context("响应缺少 items")
}
impl User<'_> {
    fn endpoint(&self, path: &str) -> String {
        if path.starts_with("/i/") || path.starts_with("/s/") || path.starts_with("/api/") {
            format!("{}{path}", self.site.base)
        } else {
            format!("{}/api/v1{path}", self.site.base)
        }
    }
    fn cookie(&self, path: &str) -> String {
        self.cookies
            .borrow()
            .iter()
            .filter(|((p, _), _)| {
                path == p
                    || path
                        .strip_prefix(p)
                        .is_some_and(|rest| p.ends_with('/') || rest.starts_with('/'))
            })
            .map(|((_, key), v)| format!("{key}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }
    fn request(&self, method: &str, path: &str, origin: Option<&str>) -> Result<RequestBuilder> {
        process::interrupted()?;
        let url = Url::parse(&self.endpoint(path))?;
        let cookie = self.cookie(url.path());
        let mut req = self
            .site
            .client
            .request(Method::from_bytes(method.as_bytes())?, url);
        if let Some(origin) = origin {
            req = req.header(header::ORIGIN, origin);
        }
        if !cookie.is_empty() {
            req = req.header(header::COOKIE, cookie);
        }
        Ok(req)
    }
    fn finish(&self, req: RequestBuilder, expected: u16) -> Result<Response> {
        let response = req.send()?;
        let status = response.status().as_u16();
        if status != expected {
            let path = response.url().path().to_owned();
            // Successful login and token responses can contain secrets.
            let reason = if status >= 400 {
                response.text()?
            } else {
                String::new()
            };
            anyhow::bail!("{path} 预期 {expected}，实际 {status} {reason}");
        }
        for cookie in response.headers().get_all(header::SET_COOKIE) {
            let mut parts = cookie.to_str()?.split(';').map(str::trim);
            let (name, value) = parts
                .next()
                .unwrap()
                .split_once('=')
                .context("Set-Cookie 缺少值")?;
            let path = parts.find_map(|p| p.strip_prefix("Path=")).unwrap_or("/");
            let key = (path.to_owned(), name.to_owned());
            if value.is_empty() {
                self.cookies.borrow_mut().remove(&key);
            } else {
                self.cookies.borrow_mut().insert(key, value.into());
            }
        }
        Ok(response)
    }
    fn raw(&self, method: &str, path: &str, body: Value, status: u16) -> Result<Response> {
        let mut req = self.request(method, path, Some(&self.site.origin))?;
        if !body.is_null() {
            req = req.json(&body);
        }
        self.finish(req, status)
    }
    fn send(&self, method: &str, path: &str, body: Value, status: u16) -> Result<Value> {
        let res = self.raw(method, path, body, status)?;
        if status == 204 || status >= 400 {
            return Ok(Value::Null);
        }
        let bytes = res.bytes()?;
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes)
            .with_context(|| format!("{method} {path} 响应 JSON 解析失败"))
    }
    fn get(&self, path: &str) -> Result<Value> {
        self.send("GET", path, Value::Null, 200)
    }
    fn login(&self, name: &str, password: &str, status: u16) -> Result<Value> {
        self.send(
            "POST",
            "/auth/login",
            json!({"username":name,"password":password}),
            status,
        )
    }
    fn upload_request(
        &self,
        path: &str,
        bytes: &[u8],
        filename: &str,
        mime: &str,
        origin: Option<&str>,
    ) -> Result<RequestBuilder> {
        let file = multipart::Part::bytes(bytes.to_vec())
            .file_name(filename.to_owned())
            .mime_str(mime)?;
        Ok(self
            .request("POST", path, origin)?
            .multipart(multipart::Form::new().part("file", file)))
    }
    fn upload(&self, path: &str, data: &[u8], status: u16) -> Result<Value> {
        let res = self.finish(
            self.upload_request(
                path,
                data,
                "photo.png",
                "image/png",
                Some(&self.site.origin),
            )?,
            status,
        )?;
        if status >= 400 {
            return Ok(Value::Null);
        }
        Ok(res.json()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_http_and_db_only() {
        assert!(loopback("http://127.0.0.1:18082").is_ok());
        for url in [
            "http://localhost:80",
            "http://127.0.0.1:12@remote/",
            "https://127.0.0.1:1",
            "http://127.0.0.1",
            "http://127.0.0.1:1/path",
        ] {
            assert!(loopback(url).is_err());
        }
        for url in [
            "postgres://remote/piccove_ux_ci",
            "postgres://127.0.0.1/piccove",
            "postgres://127.0.0.1/piccove_ux_ci?host=remote",
        ] {
            assert!(Db::new(url).is_err());
        }
        assert!(Db::new("postgresql://user:pass@127.0.0.1:5432/piccove_ux_ci").is_ok());
    }
}
