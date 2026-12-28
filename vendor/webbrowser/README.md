# webbrowser

egui 0.27 needs `webbrowser` 0.8 to open links. That version has a known
security hole (RUSTSEC-2026-0257), which is only closed in a version that
egui 0.27 cannot use.

AJProxy shows no links that open in the browser of the system, so this empty
crate takes its place. Remove it together with the update to a newer egui.
