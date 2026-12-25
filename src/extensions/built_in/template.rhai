// name: My extension
// version: 1.0
// author:
// description: Describe here what it does.

// Keep the functions that you need and delete the others.
//
// request:  method, path, url, host, headers, body
// response: status, headers, body
// both:     header(name), has_header(name), set_header(name, value), remove_header(name)
// tools:    log(text), report(severity, title, detail), matches(text, pattern),
//           find_all(text, pattern), replace_all(text, pattern, new_text),
//           base64_encode(text), base64_decode(text)
//
// Language: https://rhai.rs/book

// Before a request is held in Intercept or sent. Changes are sent.
fn on_request(request) {
    if request.host == "example.com" {
        request.set_header("X-Test", "1");
    }
}

// Before a response reaches the client. Changes are sent.
fn on_response(request, response) {
    if request.host == "example.com" {
        response.body = response.body.replace_all("Example", "Changed");
    }
}

// After a request is complete. Changes have no effect here.
fn on_captured(request, response) {
    if response.status >= 500 {
        report("info", "Server error", request.method + " " + request.path);
    }
}
