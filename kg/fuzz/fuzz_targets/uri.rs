#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    // URI parsing and VCS path parsing accept untrusted text.
    if let Ok(uri) = text.parse::<kg::SymbolUri>() {
        let reparsed: kg::SymbolUri = uri.as_str().parse().expect("canonical URI must parse");
        assert_eq!(reparsed, uri);
    }
    let _ = kg::parse_git_status(text);
    let _ = kg::parse_changed_paths(text);
});
