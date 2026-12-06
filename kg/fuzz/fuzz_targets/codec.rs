#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // The codec is the trust boundary for on-disk data. Neither decoder may
    // panic, allocate unbounded memory, or accept trailing bytes.
    let _ = kg::decode_record::<kg::CodeEdge>(data);
    let _ = kg::decode_record::<kg::CodeEntityNode>(data);
    let _ = kg::decode_record::<kg::FileIndex>(data);
});
