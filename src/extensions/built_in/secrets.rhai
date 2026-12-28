// name: Secrets in responses
// version: 1.0
// author: AJProxy
// description: Looks for access keys, tokens and private keys in responses.

const PATTERNS = [
    ["AWS access key", "\\b((?:AKIA|ASIA)[0-9A-Z]{16})\\b"],
    ["GitHub token", "\\b(gh[pousr]_[0-9A-Za-z]{36,})\\b"],
    ["Google API key", "\\b(AIza[0-9A-Za-z_-]{35})\\b"],
    ["Slack token", "\\b(xox[abprs]-[0-9A-Za-z-]{10,})\\b"],
    ["Stripe secret key", "\\b(sk_live_[0-9A-Za-z]{20,})\\b"],
    ["Private key", "-----BEGIN (?:[A-Z]+ )*PRIVATE KEY-----"],
];

fn on_captured(request, response) {
    let body = response.body;
    for pattern in global::PATTERNS {
        for secret in find_all(body, pattern[1]) {
            report("high", pattern[0], secret);
        }
    }
}
