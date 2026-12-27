fn main() {
    let files = [
        "hand_garble.c",
        "modified_md5.c",
        "omg_hax.c",
        "playfair.c",
        "sap_hash.c",
    ];
    let mut build = cc::Build::new();
    for file in files {
        build.file(format!("csrc/{file}"));
        println!("cargo::rerun-if-changed=csrc/{file}");
    }
    println!("cargo::rerun-if-changed=csrc/omg_hax.h");
    // The code reads bytes through `uint32_t*`, so type-based alias analysis must stay off.
    build
        .flag_if_supported("-fno-strict-aliasing")
        // sap_hash reads a buffer that it fills only in part. This makes the result repeatable.
        .flag_if_supported("-ftrivial-auto-var-init=zero")
        .warnings(false)
        .compile("playfair");
}
