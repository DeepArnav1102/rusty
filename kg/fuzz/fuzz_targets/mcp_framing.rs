#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    // The stdio server parses one JSON-RPC request per line. Parsing must never
    // panic; the server turns every failure into a protocol error.
    let _ = kg::mcp::protocol::parse_request(text);
});
