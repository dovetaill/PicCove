export type OAuthRedirectDiagnostic =
  | { kind: 'missing' }
  | { kind: 'ok'; origin: string }
  | {
      kind: 'remote_loopback' | 'non_https_public' | 'origin_mismatch';
      callbackOrigin: string;
      currentOrigin: string;
      message: string;
      commandHint?: string;
    };

function isLoopbackHost(hostname: string): boolean {
  return (
    hostname === 'localhost' ||
    hostname === '127.0.0.1' ||
    hostname === '[::1]' ||
    hostname === '::1'
  );
}

export function inspectOAuthRedirectUri(
  redirectUri: string | null | undefined,
  currentOrigin: string,
): OAuthRedirectDiagnostic {
  if (!redirectUri) return { kind: 'missing' };
  let callbackUrl: URL;
  let browserUrl: URL;
  try {
    callbackUrl = new URL(redirectUri);
    browserUrl = new URL(currentOrigin);
  } catch {
    return { kind: 'missing' };
  }
  const callbackOrigin = callbackUrl.origin;
  const callbackLoopback = isLoopbackHost(callbackUrl.hostname);
  const browserLoopback = isLoopbackHost(browserUrl.hostname);

  if (callbackLoopback && !browserLoopback) {
    return {
      kind: 'remote_loopback',
      callbackOrigin,
      currentOrigin,
      message:
        '服务端 PUBLIC_BASE_URL 仍为本机回环地址（127.0.0.1 / localhost），你在远程浏览器完成云盘登录时会跳向你自己的电脑而非服务器。请先为站点配置公网 HTTPS 域名。',
      commandHint: 'sudo piccovectl config --domain 你的域名',
    };
  }

  if (callbackUrl.protocol === 'http:' && !callbackLoopback) {
    return {
      kind: 'non_https_public',
      callbackOrigin,
      currentOrigin,
      message:
        'Google Cloud 与 Microsoft Entra 均要求公网 Web 重定向 URI 必须使用 https://（仅本机 localhost 例外）。请先启用 HTTPS 域名后再配置云盘授权。',
      commandHint: 'sudo piccovectl config --domain 你的域名',
    };
  }

  if (callbackOrigin !== browserUrl.origin) {
    return {
      kind: 'origin_mismatch',
      callbackOrigin,
      currentOrigin,
      message:
        '你当前访问后台的地址与服务端配置的正式站点地址不一致。直接发起授权可能被跨站保护拦截（403）或在回调时找不到当前域的登录会话（401），请先切换到正式站点地址操作。',
    };
  }

  return { kind: 'ok', origin: callbackOrigin };
}

export type ParsedGoogleClientJson =
  | {
      ok: true;
      clientId: string;
      clientSecret: string;
      projectId?: string;
      warning?: string;
    }
  | {
      ok: false;
      error: string;
    };

export function parseGoogleClientJson(
  rawText: string,
  expectedRedirectUri?: string | null,
): ParsedGoogleClientJson {
  let data: unknown;
  try {
    data = JSON.parse(rawText);
  } catch {
    return {
      ok: false,
      error:
        '所选文件不是有效的 JSON，请选择在 Google Cloud 创建 Web 客户端时下载的 JSON 文件。',
    };
  }
  if (!data || typeof data !== 'object' || Array.isArray(data)) {
    return { ok: false, error: 'JSON 内容格式无效，未识别到客户端凭据对象。' };
  }
  const record = data as Record<string, unknown>;
  if (record.installed && typeof record.installed === 'object') {
    return {
      ok: false,
      error:
        '这是「桌面应用 (Desktop app)」凭据。网页回调授权必须创建「Web 应用 (Web application)」类型的 OAuth 客户端。',
    };
  }
  if (record.type === 'service_account') {
    return {
      ok: false,
      error:
        '这是「服务账号 (Service Account)」密钥。请前往「凭据 → 创建凭据 → OAuth 客户端 ID」选择「Web 应用」。',
    };
  }
  const web = record.web;
  if (!web || typeof web !== 'object' || Array.isArray(web)) {
    return {
      ok: false,
      error:
        '未找到 Web 客户端字段（web），请确认下载的是「Web 应用」类型的 OAuth 客户端 JSON。',
    };
  }
  const webObj = web as Record<string, unknown>;
  const clientId =
    typeof webObj.client_id === 'string' ? webObj.client_id.trim() : '';
  const clientSecret =
    typeof webObj.client_secret === 'string' ? webObj.client_secret.trim() : '';
  const projectId =
    typeof webObj.project_id === 'string' && webObj.project_id.trim()
      ? webObj.project_id.trim()
      : undefined;

  if (!clientId) {
    return { ok: false, error: 'JSON 中缺少 client_id 字段。' };
  }
  if (!clientSecret) {
    return {
      ok: false,
      error:
        '此 JSON 不含 client_secret（Google 仅在首次创建密钥弹窗中下载的文件才包含完整密钥）。请手动粘贴密钥，或在该客户端内新增密钥并立即下载 JSON。',
    };
  }

  let warning: string | undefined;
  if (expectedRedirectUri && Array.isArray(webObj.redirect_uris)) {
    const uris = webObj.redirect_uris.filter(
      (item): item is string => typeof item === 'string',
    );
    if (!uris.includes(expectedRedirectUri)) {
      warning =
        '提示：此 JSON 文件内的回调列表未包含当前站点回调地址。若你刚在云控制台补填并保存了重定向 URI，可直接继续授权；否则请先去保存回调地址。';
    }
  }

  return { ok: true, clientId, clientSecret, projectId, warning };
}

export function looksLikeUuidSecretId(value: string): boolean {
  return /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(
    value.trim(),
  );
}

export type OAuthErrorCode =
  | 'state_expired'
  | 'access_denied'
  | 'token_exchange_failed'
  | 'missing_refresh_token'
  | 'drive_api_failed'
  | 'account_mismatch';

export const OAUTH_ERROR_DETAILS: Record<
  string,
  { title: string; description: string; step: number }
> = {
  access_denied: {
    title: '未获得云盘授权（已取消或应用访问被拒）',
    description:
      '你可能点击了取消；若是 Google 报 403 access_denied，通常是同意屏幕仍处于 Testing 测试版且未添加当前邮箱为测试用户（建议在 Audience 点击「发布应用」切为正式版）；若是微软账号，请检查应用注册是否选了支持个人账户的多租户选项（common）。',
    step: 2,
  },
  token_exchange_failed: {
    title: '授权码换取令牌失败（请核对客户端密钥）',
    description:
      '服务端使用 Client ID 与 Client Secret 换取令牌被拒绝。OneDrive 用户请重点检查是否误复制了 UUID 格式的「机密 ID (Secret ID)」，应复制「值 (Value)」；Google 用户请确认粘贴了完整的 client_secret。',
    step: 2,
  },
  missing_refresh_token: {
    title: '云盘未返回长期刷新令牌（refresh_token）',
    description:
      '离线长期访问需要云盘签发 refresh_token。OneDrive 请确认应用权限包含 offline_access 并在授权页同意；Google 请在授权确认页完整勾选云端硬盘权限后重新授权。',
    step: 3,
  },
  drive_api_failed: {
    title: '授权成功但读取云盘空间信息失败',
    description:
      '若是 Google Drive，绝大多数是因为同一个 Google Cloud 项目尚未启用「Google Drive API（drive.googleapis.com）」；若是 OneDrive，请确认该微软账号已开通可用 OneDrive 云盘空间并授予了 Files.ReadWrite.All 权限。',
    step: 1,
  },
  account_mismatch: {
    title: '重新授权所选账号与当前存储实例不一致（已安全拦截）',
    description:
      '为保护当前存储实例内已托管的历史图片不断链，重新授权必须使用原绑定的同一个云盘账号登录。如需接入另一个新云盘账号，请点击「添加远程 / 云端存储」单独新建实例。',
    step: 4,
  },
  state_expired: {
    title: '本次 OAuth 授权会话已过期或失效',
    description:
      '单次跳转授权会话有效期为 10 分钟，且不能重复刷新旧回调链接。请重新打开存储配置并发起浏览器授权。',
    step: 4,
  },
};
