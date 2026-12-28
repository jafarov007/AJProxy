# zbus

egui 0.27 needs `zbus` 3 to talk to screen readers. A message with a header
field or flag that it does not know ends its connection (RUSTSEC-2026-0724).
The correction is only in version 6.9, which egui 0.27 cannot use.

This is version 3.15.2 with that correction: unknown fields and flags are
ignored, as the specification of D-Bus says. The changes are marked with
"AJProxy" in `message_field.rs`, `message_fields.rs` and `message_header.rs`,
and `src/testing/desktop_bus.rs` tests them. Tests and examples of the library
are left out.

Remove it together with the update to a newer egui.
