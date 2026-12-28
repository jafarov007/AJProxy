// name: Security headers
// version: 1.0
// author: AJProxy
// description: Reports pages without protective headers, and cookies without protective attributes.

fn on_captured(request, response) {
    let is_https = request.url.starts_with("https://");

    for header in response.headers {
        if header.name.to_lower() != "set-cookie" {
            continue;
        }
        let name = header.value.split("=")[0];
        let attributes = header.value.to_lower();
        if !attributes.contains("httponly") {
            report("low", "Cookie without HttpOnly", name + " can be read by scripts");
        }
        if is_https && !attributes.contains("secure") {
            report("low", "Cookie without Secure", name + " is also sent without encryption");
        }
        if !attributes.contains("samesite") {
            report("info", "Cookie without SameSite", name + " relies on the default of the browser");
        }
    }

    if response.status != 200 || !response.header("content-type").contains("text/html") {
        return;
    }
    let policy = response.header("content-security-policy");
    if policy == "" {
        report("low", "No Content-Security-Policy", "Nothing limits which scripts can run");
    }
    if is_https && !response.has_header("strict-transport-security") {
        report("low", "No Strict-Transport-Security", "Browsers may use an unencrypted connection first");
    }
    if !response.has_header("x-frame-options") && !policy.contains("frame-ancestors") {
        report("low", "Page can be framed", "Neither X-Frame-Options nor frame-ancestors is set");
    }
    if !response.has_header("x-content-type-options") {
        report("info", "No X-Content-Type-Options", "Browsers may guess the type of files");
    }
}
