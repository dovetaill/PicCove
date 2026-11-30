package app.piccove.android;

import java.net.IDN;
import java.net.URI;

final class ServerAddress {
    static String parse(String text, boolean debug) {
        try {
            URI input = new URI(text.trim());
            String authority = input.getRawAuthority();
            if (authority == null || authority.contains("@") || authority.endsWith(":")
                    || input.getRawQuery() != null || input.getRawFragment() != null
                    || !(input.getRawPath().isEmpty() || "/".equals(input.getRawPath()))) {
                throw new IllegalArgumentException();
            }
            if (!authority.startsWith("[")) {
                int port = authority.indexOf(':');
                String name = port < 0 ? authority : authority.substring(0, port);
                if (name.isEmpty()) throw new IllegalArgumentException();
                authority = IDN.toASCII(name, IDN.USE_STD3_ASCII_RULES)
                        + (port < 0 ? "" : authority.substring(port));
            }
            URI uri = new URI(input.getScheme() + "://" + authority).parseServerAuthority();
            String host = uri.getHost();
            boolean local = "127.0.0.1".equals(host) || "localhost".equalsIgnoreCase(host)
                    || "10.0.2.2".equals(host) || "[::1]".equals(host);
            if (host == null || uri.getPort() == 0 || uri.getPort() > 65535
                    || !("https".equals(uri.getScheme()) || (debug && local && "http".equals(uri.getScheme())))) {
                throw new IllegalArgumentException();
            }
            return uri.getScheme() + "://" + uri.getRawAuthority();
        } catch (Exception e) {
            throw new IllegalArgumentException("请输入 HTTPS 网站地址，不含路径、账号或参数");
        }
    }
}
