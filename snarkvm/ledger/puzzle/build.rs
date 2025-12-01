// Copyright (c) 2019-2025 ZPN Inc.
// This file is part of the snarkOS library.

// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at:

// http://www.apache.org/licenses/LICENSE-2.0

// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

// build.rs
// extern crate cc;
use std::env;

fn main() {
    let out_dir = env::current_dir().unwrap();
    #[cfg(debug_assertions)]
    let lib_dir = out_dir.join("./soc_sdk/debug/pzksdk/");
    #[cfg(not(debug_assertions))]
    let lib_dir = out_dir.join("./soc_sdk/release/pzksdk/");
    // let s_f =lib_dir.join("src/linux/driver/pzksdk.rs");
    // let source_files = vec!["src/lib.rs"];
        // Set CC environment variable to choose an alternative C compiler.
    // Optimization level depends on whether or not --release is passed
    // or implied.
    // let mut cc = cc::Build::new();

    // let c_src_dir = PathBuf::from("src");
    // let files = vec![c_src_dir.join("lib.c")];
    // let mut cc_opt = None;
    let libdir_str = lib_dir.join("lib");
    let mut ld = env::var("LD_LIBRARY_PATH").unwrap_or_default();
    ld =format!("{:?}:", lib_dir) + &ld;
    env::set_var("LD_LIBRARY_PATH", ld);
    println!(
        "cargo:rustc-link-search=native={}",
        libdir_str.to_str().unwrap()
    );
    // println!("cargo:rustc-link-lib=static=pzk_sdk_static");
    // println!("cargo:rustc-link-lib=dylib=pzk_sdk");
    println!("cargo:rustc-link-lib=dylib=pthread");
    println!("cargo:rustc-link-lib=dylib=stdc++");
    println!("cargo:rustc-link-lib=dylib=gmp");
    println!("cargo:rustc-link-lib=dylib=gmpxx");
    // println!("cargo:include=./soc_sdk/src/rust_api");
    // println!("cargo:include={}", lib_dir.join("kyinclude").to_str().unwrap());

    println!(
        "cargo:rerun-if-changed={}/pzk_sdk",
        libdir_str.to_str().unwrap()
    );
}
