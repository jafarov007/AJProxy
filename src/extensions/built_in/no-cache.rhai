// name: Always load anew
// version: 1.0
// author: AJProxy
// description: Removes the headers that let servers answer "304 Not Modified", so that every response has a body.

fn on_request(request) {
    if request.has_header("If-None-Match") {
        request.remove_header("If-None-Match");
    }
    if request.has_header("If-Modified-Since") {
        request.remove_header("If-Modified-Since");
    }
}
