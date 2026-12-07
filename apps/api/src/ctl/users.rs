use super::*;

pub(super) fn sql_literal(value: &str) -> Result<String> {
    ensure!(!value.contains('\0'), "SQL 文本不能含 NUL");
    Ok(format!("'{}'", value.replace('\'', "''")))
}

pub(super) fn postgres_database(rt: &Runtime, root: &Path, db: &str, sql: &str) -> Result<String> {
    let mut input = tempfile::tempfile_in(temp_root()).context("创建私有 SQL 输入文件失败")?;
    writeln!(input, "SET standard_conforming_strings = on;\n{sql}")?;
    input.rewind()?;
    rt.command(
        &mut compose_command(
            root,
            &[
                "exec",
                "-T",
                "postgres",
                "psql",
                "-X",
                "-v",
                "ON_ERROR_STOP=1",
                "-U",
                "piccove",
                "-d",
                db,
                "-Atq",
                "-f",
                "-",
            ],
        ),
        Some(input),
        None,
        600,
    )
}

pub(super) fn postgres_stdin(rt: &Runtime, root: &Path, sql: &str) -> Result<String> {
    postgres_database(rt, root, "piccove", sql)
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(super) enum Password {
    Prompt,
    Generate,
    Stdin,
}
impl Password {
    fn read(self, rt: &Runtime) -> Result<String> {
        match self {
            Self::Generate => account::generate_password(),
            Self::Stdin => {
                let mut line = String::new();
                ensure!(io::stdin().read_line(&mut line)? != 0, "标准输入中缺少密码");
                if line.ends_with('\n') {
                    line.pop();
                    if line.ends_with('\r') {
                        line.pop();
                    }
                }
                Ok(line)
            }
            Self::Prompt => {
                let password = terminal::prompt_secret("请输入新密码：", &rt.cancelled)?;
                ensure!(
                    password == terminal::prompt_secret("请再次输入新密码：", &rt.cancelled)?,
                    "两次输入的密码不一致"
                );
                Ok(password)
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub(super) enum Action {
    List,
    TokenList,
    TokenCreate {
        name: String,
        spiderflow: bool,
        private: bool,
        expires_days: Option<i32>,
    },
    TokenRevoke {
        all: bool,
        id: Option<uuid::Uuid>,
    },
    Passwd {
        password: Password,
        revoke: bool,
    },
    Create {
        password: Password,
        admin: bool,
        quota: i64,
    },
    Disable,
    Enable,
    ResetAuth {
        totp: bool,
        passkeys: bool,
    },
}

impl Action {
    pub(super) fn parse(name: &str) -> Result<Self> {
        Ok(match name {
            "list" => Self::List,
            "token-list" => Self::TokenList,
            "token-create" => Self::TokenCreate {
                name: String::new(),
                spiderflow: false,
                private: false,
                expires_days: None,
            },
            "token-revoke" => Self::TokenRevoke {
                all: false,
                id: None,
            },
            "passwd" => Self::Passwd {
                password: Password::Prompt,
                revoke: false,
            },
            "create" => Self::Create {
                password: Password::Prompt,
                admin: false,
                quota: 1 << 30,
            },
            "disable" => Self::Disable,
            "enable" => Self::Enable,
            "reset-auth" => Self::ResetAuth {
                totp: false,
                passkeys: false,
            },
            _ => bail!("未知 user 子命令"),
        })
    }

    pub(super) fn option(
        &mut self,
        flag: &str,
        words: &mut impl Iterator<Item = String>,
    ) -> Result<()> {
        match (self, flag) {
            (Self::TokenCreate { name, .. }, "--name") => {
                let value = words.next().context("缺少令牌名称")?;
                *name = account::token_name(&value)
                    .map_err(anyhow::Error::msg)?
                    .to_owned();
            }
            (Self::TokenCreate { spiderflow, .. }, "--preset") => {
                *spiderflow = match words.next().as_deref() {
                    Some("upload") => false,
                    Some("spiderflow") => true,
                    _ => bail!("--preset 须为 upload 或 spiderflow"),
                };
            }
            (Self::TokenCreate { private, .. }, "--private") => *private = true,
            (Self::TokenCreate { expires_days, .. }, "--expires-days") => {
                let days = words
                    .next()
                    .context("缺少有效天数")?
                    .parse()
                    .context("有效天数须为整数")?;
                *expires_days = Some(account::token_expiry_days(days).map_err(anyhow::Error::msg)?);
            }
            (Self::TokenRevoke { all, .. }, "--all") => *all = true,
            (Self::TokenRevoke { id, .. }, "--id") => {
                *id = Some(
                    words
                        .next()
                        .context("缺少令牌 ID")?
                        .parse()
                        .context("令牌 ID 须为 UUID")?,
                );
            }
            (
                Self::Passwd { password, .. } | Self::Create { password, .. },
                "--generate" | "--password-stdin",
            ) => {
                ensure!(
                    *password == Password::Prompt,
                    "--generate 与 --password-stdin 不能同时使用"
                );
                *password = if flag == "--generate" {
                    Password::Generate
                } else {
                    Password::Stdin
                };
            }
            (Self::Passwd { revoke, .. }, "--revoke-tokens") => *revoke = true,
            (Self::Create { admin, .. }, "--admin") => *admin = true,
            (Self::Create { quota, .. }, "--quota-gb") => {
                let gb = words
                    .next()
                    .context("缺少配额")?
                    .parse::<u64>()
                    .context("配额须为正整数 GiB")?;
                ensure!(gb >= 1, "配额至少为 1 GiB");
                *quota = gb
                    .checked_mul(1 << 30)
                    .and_then(|n| i64::try_from(n).ok())
                    .context("配额超过数据库可保存的字节数")?;
            }
            (Self::ResetAuth { totp, passkeys }, "--totp" | "--passkeys" | "--all") => {
                *totp |= flag != "--passkeys";
                *passkeys |= flag != "--totp";
            }
            _ => bail!("当前 user 子命令不支持参数 {flag}"),
        }
        Ok(())
    }
}

const CLEAR_LIMITS: &str = "DELETE FROM rate_limits WHERE key IN
    ('login:fail:' || LOWER(target.username), 'security:' || target.id::text);";
const CLEAR_SESSIONS: &str = "DELETE FROM sessions WHERE user_id=target.id;";
const CLEAR_TOKENS: &str = "IF to_regclass('public.api_tokens') IS NOT NULL THEN
    DELETE FROM api_tokens WHERE user_id=target.id; END IF;";

fn list(rt: &Runtime, root: &Path) -> Result<()> {
    let rows = postgres_stdin(
        rt,
        root,
        r"SELECT to_regclass('public.passkeys') IS NOT NULL AS has_passkeys \gset
\if :has_passkeys
\set passkeys '(SELECT count(*) FROM passkeys p WHERE p.user_id=u.id)'
\else
\set passkeys '0'
\endif
SELECT concat_ws(chr(9),u.username, CASE WHEN is_admin THEN 'admin' ELSE 'user' END,
    CASE WHEN disabled THEN '已禁用' ELSE '正常' END,
    pg_size_pretty(COALESCE((SELECT sum(size_bytes) FROM images i WHERE i.user_id=u.id
        AND (i.deleted_at IS NULL OR to_jsonb(i)->>'upload_state'='uploading')),0)),
    pg_size_pretty(quota_bytes), CASE WHEN to_jsonb(u)->>'totp_secret' IS NULL THEN '否' ELSE '是' END, :passkeys)
    FROM users u ORDER BY created_at,id;",
    )?;
    print!("用户名\t角色\t状态\t已用\t配额\tTOTP\tPasskey 数\n{rows}");
    Ok(())
}

pub(super) fn run(rt: &Runtime, root: &Path, username: &str, action: Action) -> Result<()> {
    if action == Action::List {
        config(rt, root)?;
        return list(rt, root);
    }
    let name = sql_literal(username)?;
    if action == Action::TokenList {
        config(rt, root)?;
        let rows = postgres_stdin(rt, root, &format!(r"SELECT id AS owner FROM users WHERE LOWER(username)=LOWER({name}) \gset
            SELECT concat_ws(chr(9), id, name, COALESCE(token_prefix,'—'), array_to_string(scopes,','),
                CASE WHEN default_public THEN '是' ELSE '否' END, COALESCE(expires_at::text,'永不过期'),
                COALESCE(last_used_at::text,'尚未使用')) FROM api_tokens WHERE user_id=:'owner' ORDER BY created_at DESC;"))
            .context("查询用户令牌失败")?;
        print!("ID\t名称\t前缀\t权限范围\t默认公开\t过期时间\t最近使用\n{rows}");
        return Ok(());
    }
    let mut created_token = None;
    let mut generated = None;
    let mut password_hash = |source: Password| -> Result<String> {
        let plain = source.read(rt)?;
        let hash = account::hash_account_password(&plain)?;
        if source == Password::Generate {
            generated = Some(plain);
        }
        sql_literal(&hash)
    };
    let changes = match action {
        Action::TokenCreate { name: ref label, spiderflow, private, expires_days } => {
            let label = sql_literal(label)?;
            let (token, prefix, hash) = account::generate_api_token()?;
            created_token = Some(token);
            let scopes = if spiderflow { &account::TOKEN_SCOPES[..] } else { &[account::IMAGES_UPLOAD] };
            let scopes = scopes.iter().map(|s| sql_literal(s)).collect::<Result<Vec<_>>>()?.join(",");
            let rate = if spiderflow { account::TOKEN_UPLOAD_RATE.to_string() } else { "NULL".into() };
            let expiry = expires_days.map_or_else(|| "NULL".into(), |days| format!("NOW()+make_interval(days => {days})"));
            let limit = account::MAX_API_TOKENS;
            format!("IF (SELECT COUNT(*) FROM api_tokens WHERE user_id=target.id) >= {limit} THEN
                    RAISE EXCEPTION '每个账号最多创建 {limit} 个 API 令牌'; END IF;
                INSERT INTO api_tokens (id,user_id,name,token_hash,token_prefix,scopes,default_public,expires_at,rate_limit_per_min)
                VALUES (gen_random_uuid(),target.id,{label},'{hash}','{prefix}',ARRAY[{scopes}],{},{expiry},{rate});", !private)
        }
        Action::TokenRevoke { id: Some(id), .. } => format!("DELETE FROM api_tokens WHERE user_id=target.id AND id='{id}';
            IF NOT FOUND THEN RAISE EXCEPTION '该用户的令牌不存在'; END IF;"),
        Action::TokenRevoke { id: None, .. } => "DELETE FROM api_tokens WHERE user_id=target.id;".into(),
        Action::Create { password, admin, quota } => {
            let hash = password_hash(password)?;
            format!("IF EXISTS (SELECT FROM users WHERE LOWER(username)=LOWER({name})) THEN
                    RAISE EXCEPTION '用户名已存在'; END IF;
                INSERT INTO users (id,username,password_hash,is_admin,quota_bytes)
                    VALUES (gen_random_uuid(),{name},{hash},{admin},{quota});")
        }
        Action::Passwd { password, revoke } => {
            let hash = password_hash(password)?;
            let tokens = if revoke { CLEAR_TOKENS } else { "" };
            format!("UPDATE users SET password_hash={hash}, security_version=security_version+1 WHERE id=target.id;
                {CLEAR_SESSIONS} {CLEAR_LIMITS} {tokens}")
        }
        Action::Disable => format!("IF target.is_admin THEN RAISE EXCEPTION '不能禁用管理员账号'; END IF;
            UPDATE users SET disabled=true, security_version=security_version+(NOT disabled)::int WHERE id=target.id;
            {CLEAR_SESSIONS} {CLEAR_TOKENS}"),
        Action::Enable => format!("UPDATE users SET disabled=false WHERE id=target.id; {CLEAR_LIMITS}"),
        Action::ResetAuth { mut totp, mut passkeys } => {
            if !totp && !passkeys {
                let choice = terminal::prompt_line(
                    "1) 仅重置 TOTP 二步验证  2) 仅清除 Passkey 通行密钥  3) 同时重置 TOTP 与 Passkey",
                    "", &rt.cancelled
                ).context("非交互模式请显式指定 --totp、--passkeys 或 --all")?;
                (totp, passkeys) = match choice.trim() {
                    "1" => (true, false),
                    "2" => (false, true),
                    "3" => (true, true),
                    _ => bail!("请选择 1、2 或 3"),
                };
            }
            let clear = if totp { format!("{},", account::CLEAR_TOTP) } else { String::new() };
            let keys = if passkeys { "DELETE FROM passkeys WHERE user_id=target.id;" } else { "" };
            format!("UPDATE users SET {clear} security_version=security_version+1 WHERE id=target.id;
                {CLEAR_SESSIONS} {CLEAR_LIMITS} {keys}")
        }
        Action::List | Action::TokenList => unreachable!(),
    };
    let lookup = if matches!(action, Action::Create { .. }) {
        String::new()
    } else {
        format!("BEGIN
                SELECT * INTO STRICT target FROM users WHERE LOWER(username)=LOWER({name}) FOR UPDATE;
            EXCEPTION WHEN no_data_found THEN RAISE EXCEPTION '用户不存在';
                WHEN too_many_rows THEN RAISE EXCEPTION '用户名匹配了多个账号';
            END;")
    };
    let role_query = if matches!(action, Action::Passwd { .. }) {
        format!("SELECT is_admin FROM users WHERE LOWER(username)=LOWER({name});")
    } else {
        String::new()
    };
    // Quote the whole DO body: a UTF-8 token name may contain any dollar-quote delimiter.
    let block = sql_literal(&format!(
        "DECLARE target users%ROWTYPE; BEGIN {lookup} {changes} END"
    ))?;
    let sql = format!(
        r"\set VERBOSITY terse
        BEGIN;
        DO {block};
        {role_query}
        COMMIT;"
    );
    let _lock = lock(root, "user")?;
    config(rt, root)?;
    let role = postgres_stdin(rt, root, &sql).context("账号事务执行失败")?;
    if let Some(token) = created_token {
        println!("API 令牌已创建，完整令牌仅显示一次：{token}");
        return Ok(());
    }
    if let Some(password) = generated {
        println!("生成的密码：{password}");
    }
    if matches!(action, Action::Passwd { .. }) {
        match role.trim() {
            "t" => {
                EnvFile::read(root)?
                    .update(root, &[(ADMIN_PASSWORD, "")])
                    .context("数据库改密已提交，清除 .env 中的管理员密码失败")?;
            }
            "f" => (),
            _ => bail!("改密事务已执行，但返回的管理员身份无效，请核对 .env"),
        }
    }
    if matches!(
        action,
        Action::ResetAuth {
            totp: true,
            passkeys: false
        }
    ) {
        println!("已重置 {username} 的二步验证并注销全部会话");
    } else {
        println!("已完成账号 {username} 的操作。");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_arguments_and_reset_2fa_alias() {
        let parse = |args: &str| Args::parse(args.split_whitespace().map(str::to_owned));
        let args =
            parse("--directory /srv/photo user create Mary --admin --quota-gb 5 --password-stdin")
                .unwrap();
        assert_eq!(args.username, "Mary");
        assert_eq!(
            args.user,
            Some(Action::Create {
                password: Password::Stdin,
                admin: true,
                quota: 5 << 30
            })
        );
        assert_eq!(
            parse("user create user_1").unwrap().user,
            Some(Action::Create {
                password: Password::Prompt,
                admin: false,
                quota: 1 << 30
            })
        );
        assert_eq!(
            parse("user passwd Mary --revoke-tokens --generate")
                .unwrap()
                .user,
            Some(Action::Passwd {
                password: Password::Generate,
                revoke: true
            })
        );
        assert_eq!(parse("user list").unwrap().user, Some(Action::List));
        assert_eq!(
            parse("user token-list Mary").unwrap().user,
            Some(Action::TokenList)
        );
        assert_eq!(parse("user token-create Mary --name 中文令牌 --preset spiderflow --private --expires-days 30").unwrap().user,
            Some(Action::TokenCreate { name: "中文令牌".into(), spiderflow: true, private: true, expires_days: Some(30) }));
        assert_eq!(
            parse("user token-create Mary --name 相册").unwrap().user,
            Some(Action::TokenCreate {
                name: "相册".into(),
                spiderflow: false,
                private: false,
                expires_days: None
            })
        );
        let id = uuid::Uuid::new_v4();
        assert_eq!(
            parse(&format!("user token-revoke Mary --id {id}"))
                .unwrap()
                .user,
            Some(Action::TokenRevoke {
                all: false,
                id: Some(id)
            })
        );
        assert_eq!(
            parse("user token-revoke Mary --all").unwrap().user,
            Some(Action::TokenRevoke {
                all: true,
                id: None
            })
        );
        for alias in ["--directory", "--install-dir"] {
            let legacy = parse(&format!("reset-2fa MiXeD {alias} /srv/photo")).unwrap();
            let current = parse("user reset-auth MiXeD --totp --directory /srv/photo").unwrap();
            assert_eq!(
                (legacy.user, legacy.username, legacy.directory),
                (current.user, current.username, current.directory)
            );
        }
        assert_eq!(
            parse("user reset-auth abc --passkeys --totp").unwrap().user,
            parse("user reset-auth abc --all").unwrap().user
        );
        for args in [
            "user",
            "user list abc",
            "user disable",
            "user enable xy",
            "user passwd abc --admin",
            "user passwd abc --generate --password-stdin",
            "user create joe --password secret",
            "user create xyz --quota-gb 0",
            "user create xyz --quota-gb 8589934592",
            "user list --passkeys",
            "user create joe --revoke-tokens",
            "user reset-auth abc --generate",
            "user token-create abc",
            "user token-create abc --name 图片 --preset other",
            "user token-create abc --name 图片 --expires-days 0",
            "user token-create abc --name 图片 --expires-days 3651",
            "user token-revoke abc",
            "user token-revoke abc --id invalid",
            "user token-revoke abc --all --id 11111111-1111-4111-8111-111111111111",
        ] {
            assert!(parse(args).is_err(), "{args}");
        }
    }

    #[test]
    fn sql_text_preserves_backslashes_and_quotes_and_rejects_nul() {
        assert_eq!(sql_literal("a'b\\c").unwrap(), "'a''b\\c'");
        assert_eq!(sql_literal("").unwrap(), "''");
        assert!(sql_literal("a\0b").is_err());
    }

    #[test]
    fn clears_only_bootstrap_password_and_preserves_owner_and_line_endings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(".env");
        fs::write(
            &path,
            "# A\r\nPICCOVE_ADMIN_PASSWORD='one\ntwo'\r\nOTHER=  3",
        )
        .unwrap();
        let before = path.metadata().unwrap();
        EnvFile::read(dir.path())
            .unwrap()
            .update(dir.path(), &[(ADMIN_PASSWORD, "")])
            .unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "# A\r\nPICCOVE_ADMIN_PASSWORD=\r\nOTHER=  3"
        );
        let after = path.metadata().unwrap();
        assert_eq!(
            (after.uid(), after.gid(), after.mode() & 0o777),
            (before.uid(), before.gid(), 0o600)
        );
        EnvFile::read(dir.path())
            .unwrap()
            .update(dir.path(), &[(ADMIN_PASSWORD, "")])
            .unwrap();
        assert_eq!(path.metadata().unwrap().ino(), after.ino());
    }
}
