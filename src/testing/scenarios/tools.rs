//! The Decoder and the Comparer.

use egui::pos2;

use crate::testing::*;
use crate::ui::kit::icon;

fn decoder(window: &mut Window, input: &str) {
    window.go("Decoder");
    window.click_at(pos2(300.0, 300.0));
    window.replace_editor(input);
}

#[test]
#[ignore = "a scenario"]
fn decoding_finds_the_steps() {
    let mut window = Window::open();
    // Base64 of an address with an encoded part.
    decoder(&mut window, "aWQlM0QxJTI2bmFtZSUzREJvYg==");
    window.must_see(&[
        "id=1&name=Bob",
        "Steps were found automatically",
        "Base64 decode",
        "URL decode",
        "Parameters",
    ]);
    window.click("Base64 decode");
    window.must_see(&["id%3D1%26name%3DBob"]);
    window.click("URL decode");
    window.click("Bob");
    assert_eq!(window.copied, "Bob");
    window.click_nth(icon::COPY, 0);
    assert_eq!(window.copied, "id=1&name=Bob");

    // Changing the result and going back the same way.
    window.click("Edit and encode again");
    window.edit("name=Bob", "name=Eve");
    window.click_nth(icon::COPY, 0);
    assert_eq!(window.copied, "aWQlM0QxJTI2bmFtZSUzREV2ZQ==");
    window.click(icon::ERASER);
    window.must_see(&["Paste something encoded"]);
}

#[test]
#[ignore = "a scenario"]
fn steps_can_be_chosen_by_hand() {
    let mut window = Window::open();
    decoder(&mut window, "hello world");
    window.click("Add step");
    window.click("SHA-256 hash");
    window.must_see(&["b94d27b9934d3e08a52e52d7da7dabfac484efe37a5380ee9088f7ace2efcde9"]);
    window.right_click("SHA-256");
    window.click("Remove this step");
    window.click("Find the steps automatically");
    window.click("Encode");
    window.must_see(&["aGVsbG8gd29ybGQ="]);
    window.click(icon::ARROWS_LEFT_RIGHT);
    window.click("Decode");
    window.must_see(&["Base64 decode"]);
    // Something that cannot be decoded is explained.
    decoder(&mut window, "not hex at all!");
    window.click("Add step");
    window.click("Hex decode");
    window.must_see(&["This step failed"]);
    // The output as new input is examined afresh.
    decoder(&mut window, "6447567a64413d3d");
    window.click("Find the steps automatically");
    window.right_click("Base64 decode");
    window.click("Remove this step");
    window.must_not_see(&["Steps were found automatically"]);
    window.click(icon::ARROWS_LEFT_RIGHT);
    window.must_see(&["Steps were found automatically"]);
}

#[test]
#[ignore = "a scenario"]
fn tokens_are_explained_and_checked() {
    // The well-known example of jwt.io.
    let token = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c";
    let site = Site::http();
    let mut window = Window::open();
    window.curl(&[
        "-H",
        &format!("Authorization: Bearer {token}"),
        &site.url("/account"),
    ]);
    window.wait("the request", |w| !w.app.history.entries.is_empty());
    decoder(&mut window, token);
    window.must_see(&[
        "John Doe",
        "HS256, a shared secret",
        "First seen in request 1, /account",
        "not checked",
    ]);
    window.fill("Secret to check it with", "wrong");
    window.click("Check");
    window.must_see(&["does not match"]);
    window.fill("wrong", "your-256-bit-secret");
    window.click("Check");
    window.must_see(&["correct"]);
}

#[test]
#[ignore = "a scenario"]
fn two_texts_are_compared() {
    let mut window = Window::open();
    window.go("Comparer");
    window.click_at(pos2(400.0, 300.0));
    window.replace_editor("first line\nsecond line\nthe same\nthe price is 5\nlast line");
    window.click_at(pos2(1100.0, 300.0));
    window.replace_editor("first line\nSecond line\nthe same\nthe price is 7\nlast line");
    window.must_see(&["2 places differ", "1 of 2"]);
    window.click(icon::ARROW_DOWN);
    window.must_see(&["2 of 2"]);
    window.click(icon::ARROW_UP);
    window.must_see(&["1 of 2"]);
    window.click("Ignore case");
    window.must_see(&["1 place differs"]);
    window.click("Only differences");
    window.must_not_see(&["last line"]);
    window.click("Only differences");
    window.click("Lines");
    window.click("Bytes");
    window.must_see(&["66 69 72 73"]);
    window.click("Words");
    window.click(icon::ARROWS_LEFT_RIGHT);
    assert!(window.app.comparer_state.left_text.contains("is 7"));
    // Editing until they are the same.
    window.click_nth(icon::PENCIL_SIMPLE, 0);
    window.edit("is 7", "is 5");
    window.click_nth(icon::PENCIL_SIMPLE, 0);
    window.must_see(&["100.0", "0 places differ"]);
    window.click(icon::ERASER);
    window.must_see(&["Two texts, side by side"]);
}

#[test]
#[ignore = "a scenario"]
fn captured_messages_are_compared() {
    let site = Site::http();
    let mut window = Window::open();
    window.visit(&[
        site.url("/api/orders/1"),
        site.url("/api/orders/2"),
        site.url("/1"),
    ]);
    window.go("Comparer");
    window.click_nth("Text", 0);
    window.fill("Number, host or path", "orders/1");
    window.click("Response 1   /api/orders/1");
    window.click("Text");
    window.click("Response 2   /api/orders/2");
    window.must_see(&["1 place differs", "Response 1", "Response 2"]);
    window.click("Response 2");
    window.click("Request 2   /api/orders/2");
    window.must_see(&["Request 2", "GET http://127"]);
    // The number that was typed comes before newer paths with this number.
    window.click("Request 2");
    window.fill("Number, host or path", "1");
    let (first, second) = (
        window.leftmost("Response 1   /api/orders/1"),
        window.leftmost("Response 3   /1"),
    );
    assert!(first.y < second.y);
}
