---
layout: post
section-type: post
title: "Writing unsafe Rust"
description: "Nine new Rust Cookbook recipes for calling C from Rust and Rust from C, each a tested crate with its unsafe code behind a safe function."
tags: [ '2026', 'rust', 'rust-cookbook', 'ffi', 'open-source', 'tutorial' ]
---

**TL;DR** — In 2017 the [Rust Cookbook](https://github.com/rust-lang-nursery/rust-cookbook) asked itself whether it should cover FFI ([#328](https://github.com/rust-lang-nursery/rust-cookbook/issues/328)), and the answer was "probably not." This month I turned that question, and a 2018 request to pass a program's arguments to C ([#504](https://github.com/rust-lang-nursery/rust-cookbook/issues/504)), into a [tracking issue](https://github.com/rust-lang-nursery/rust-cookbook/issues/945) and nine recipes, all now [in the book](https://rust-lang-nursery.github.io/rust-cookbook/ffi.html). Five call C from Rust and four call Rust from C. Each one is a crate that CI builds and runs, C included. Here's a tour, in small pieces of code.

## What "no" was protecting against

The objection in [#328](https://github.com/rust-lang-nursery/rust-cookbook/issues/328) was a good one. FFI code that compiles isn't necessarily correct, because the compiler can't see the other side of the boundary. Every assumption about who owns a pointer, how long it lives and what the memory looks like is yours to get right. And a cookbook snippet gets copied without the paragraph that explains why it was safe.

What changed since then is mostly the language. The 2024 edition makes the boundary visible: you write `unsafe extern` and `#[unsafe(no_mangle)]`, so every place where you're vouching for the other side says so. Since Rust 1.81, a panic that reaches C stops the program instead of corrupting it. Small additions like C string literals took a lot of hand-written NUL bookkeeping off the table.

So the tracking issue answers [#328](https://github.com/rust-lang-nursery/rust-cookbook/issues/328) with rules every FFI recipe has to follow. It's a real crate that CI builds and runs. Every `unsafe` block has a comment saying which promise of the C side makes it sound. The unsafe code sits behind a safe function, so the rest of the program never touches it. And nothing is wrong on purpose: a pitfall is shown by the code that avoids it. For the full story, the section's intro sends readers to the [Rustonomicon](https://doc.rust-lang.org/nomicon/ffi.html) and the [Rust FFI Omnibus](http://jakegoulding.com/rust-ffi-omnibus/).

## Calling C, and hearing back when it fails

The first recipe ([#992](https://github.com/rust-lang-nursery/rust-cookbook/pull/992)) asks the C library for the machine's host name. It's about the smallest real FFI call there is, and it already shows the C conventions you meet everywhere:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/libc/src/bin/hostname.rs#L7-L13
let mut buf = [0u8; 256];
// SAFETY: `buf` is valid for writes of `buf.len()` bytes for the whole call, and
// `gethostname` writes no more than the length it is given.
let rc = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
if rc != 0 {
    // C functions report what went wrong through `errno`, which this reads.
    return Err(io::Error::last_os_error());
```

C doesn't allocate a string for you. You hand it a buffer and its size, and it fills in what fits. When something goes wrong it returns -1 and leaves the reason in a global called `errno`, which Rust's standard library already knows how to turn into an ordinary `io::Error`. The comment above the `unsafe` block is the part I care most about. It says exactly what we're promising: the buffer is really as big as we claim, for as long as C is writing to it.

Getting the name back out is where older code would reach for a second `unsafe` block, trusting C to have ended the string with a NUL:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/libc/src/bin/hostname.rs#L16-L18
let name = CStr::from_bytes_until_nul(&buf)
    .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "host name is not terminated"))?;
Ok(name.to_string_lossy().into_owned())
```

We don't have to trust it. If the name filled the whole buffer, C may not have terminated it, and this returns an error instead of reading past the end.

## Handing C the program's arguments

[#504](https://github.com/rust-lang-nursery/rust-cookbook/issues/504) asked how to pass `argc` and `argv` to a C library, ideally without allocating. You can't avoid the allocation: Rust's standard library doesn't keep the original array the operating system handed the process. So the recipe builds one, and the whole design is about keeping it alive:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/argv/src/main.rs#L12-L19
struct CArgs {
    argc: c_int,
    /// Owns each argument as NUL-terminated bytes, which C may read or write. Only `argv`
    /// reads it, through the pointers.
    _strings: Vec<Vec<u8>>,
    /// Pointers into `strings`, followed by a NULL.
    argv: Vec<*mut c_char>,
}
```

The struct owns two things: the bytes of every argument, and the array of pointers C actually receives. C only ever gets pointers, so whatever they point at has to outlive the call, and keeping both in one value makes that automatic. The strings are plain byte vectors rather than Rust's C-string type for a less obvious reason: C's `char **` lets the library write through those pointers, and some argument parsers do. And the leading underscore on that field is honest, because nothing in Rust ever reads it. It's there only to own the memory.

Building the pointer array is three lines:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/argv/src/main.rs#L29-L31
let mut argv: Vec<*mut c_char> =
    strings.iter_mut().map(|s| s.as_mut_ptr().cast()).collect();
argv.push(ptr::null_mut());
```

The comment above it in the source answers the question I'd ask in review: why are these pointers still valid after the vector moves into the struct? Because moving a vector only copies its small header, the pointer, length and capacity, while the bytes stay where they are on the heap. The last line adds the terminator C expects, a null pointer after the last argument.

The C side is a stand-in for a real library's `init(argc, argv)`:

```c source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/argv/src/args.c#L6-L15
int print_args(int argc, char **argv) {
    int n = 0;
    while (argv[n] != NULL) {
        printf("argv[%d] = %s\n", n, argv[n]);
        n++;
    }
    printf("argc = %d\n", argc);
    fflush(stdout);
    return n;
}
```

It walks the array until it finds that null, the way C code does, so it doubles as a check that Rust built the array correctly. The test passes three arguments, including one with a non-ASCII character, and asserts that C found exactly three.

## Letting C call back into Rust

The C library's `qsort` sorts anything, as long as you give it a function that compares two elements. It passes those elements as untyped pointers, because C has no generics. Rust does, and that turns out to fit nicely:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/libc/src/bin/qsort.rs#L5-L10
unsafe extern "C" fn compare<T: Ord>(a: *const c_void, b: *const c_void) -> c_int {
    // SAFETY: `c_sort` only gives `qsort` a slice of `T`, so every pointer it passes here
    // points at a valid, aligned `T`.
    let (a, b) = unsafe { (&*a.cast::<T>(), &*b.cast::<T>()) };
    a.cmp(b) as c_int
}
```

This is one function in the source, but the compiler makes a separate copy for every type it's used with, so sorting numbers and sorting strings hand C two different callbacks, each of which knows exactly what it's looking at. It's marked `unsafe` because it trusts the pointers it's given. And the answer `qsort` wants, negative, zero or positive, is exactly what Rust's ordering already is.

Rust strings are safe to sort this way too, which surprised me at first. `qsort` moves elements around by copying their bytes, and that's also all a move is in Rust. If the comparison ever panics, the program stops rather than letting the panic unwind into C.

## Generating the declarations with bindgen

Declaring C functions by hand works until someone changes the header. bindgen reads the header during the build and writes the Rust side for you:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/bindgen/build.rs#L8-L14
bindgen::Builder::default()
    .header("src/geometry.h")
    // Only what this header declares, not everything it includes.
    .allowlist_file("src/geometry.h")
    .rust_edition(bindgen::RustEdition::Edition2024)
    // Rerun this script when the header changes.
    .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
```

Two settings matter. Restricting the output to this one header keeps bindgen from translating everything it includes, which would pull in half of the system headers. And asking for the 2024 edition makes it emit `unsafe extern` blocks, so the generated code follows the same rules as the code around it. The callback line tells Cargo to rerun this step whenever the header changes, so the bindings can't quietly go stale.

My favorite part of the output is a block of checks bindgen writes for every struct:

```rust
const _: () = {
    ["Size of Point"][::std::mem::size_of::<Point>() - 16usize];
    ["Alignment of Point"][::std::mem::align_of::<Point>() - 8usize];
    ["Offset of field: Point::x"][::std::mem::offset_of!(Point, x) - 0usize];
    ["Offset of field: Point::y"][::std::mem::offset_of!(Point, y) - 8usize];
};
```

Each line indexes a one-element array with the difference between what Rust thinks and what the C compiler reported. If they ever disagree about the struct's size, alignment or the position of a field, the index is out of range or the subtraction underflows, and the crate stops compiling. It's a layout bug caught at build time, instead of a corrupted value at runtime.

## Using a -sys crate

Most of this crates.io category is `-sys` crates. A `-sys` crate finds or builds a C library, links it, and declares its functions exactly as C has them, without making anything safe. The safe API is another crate's job. The recipe uses zlib through `libz-sys` and writes that safe layer itself:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/libz/src/main.rs#L14-L21
let mut crc = 0;
// zlib takes the length as a 32-bit `uInt`, so feed it larger inputs in pieces.
for chunk in data.chunks(uInt::MAX as usize) {
    // SAFETY: `chunk` is valid for reads of `chunk.len()` bytes, which fits in a `uInt`.
    crc = unsafe { crc32(crc, chunk.as_ptr(), chunk.len() as uInt) };
}
// A CRC-32 always fits in 32 bits, even though zlib returns it in a C `unsigned long`.
crc as u32
```

The loop is the interesting part. zlib's checksum function takes the length as a 32-bit integer, but a Rust slice can be longer than that. Converting the length directly would truncate it, and the function would checksum less data than you gave it, without any error. Feeding it pieces that each fit makes the conversion safe, and the comment says why. This kind of mismatch between C's types and Rust's is what most `-sys` wrappers end up handling somewhere.

## Exporting a Rust function to C

The other direction starts with two attributes and a crate type:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/export/src/lib.rs#L16-L27
#[unsafe(no_mangle)]
pub unsafe extern "C" fn count_words(text: *const c_char) -> c_int {
    if text.is_null() {
        return -1;
    }
    // SAFETY: the caller promises a valid NUL-terminated string, as documented above.
    let text = unsafe { CStr::from_ptr(text) };
    match text.to_str() {
        Ok(text) => c_int::try_from(word_count(text)).unwrap_or(c_int::MAX),
        Err(_) => -1,
    }
}
```

`#[unsafe(no_mangle)]` keeps the function's name exactly `count_words`, so a C linker can find it. Writing `unsafe` there is how you tell the compiler you've checked that nothing else exports the same name, because two would be undefined behavior. The function itself is a thin guard. It turns away a null pointer and text that isn't valid UTF-8, then hands an ordinary string slice to `word_count`, which is plain Rust that doesn't know C exists. Building the crate as a `staticlib` gives C a `.a` file to link against.

## The bug in my own test

The rule that CI builds and runs the C meant writing a test that compiles a C program against the Rust library. My first version looked for the `.a` file next to the test binary, and it passed on my Mac.

It failed in a clean Linux container. `cargo test` never builds the static library, because tests link Rust's own library format instead. The `.a` my test had found was left over from a command I'd run by hand a few minutes earlier, to ask rustc which system libraries a C program would need to link alongside it. So now the test builds the library itself and asks Cargo where it put it:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/export/tests/c_program.rs#L55-L59
let output = Command::new(env!("CARGO"))
    .args(["build", "--quiet", "--lib", "--message-format=json"])
    .args(["--package", env!("CARGO_PKG_NAME")])
    .output()
    .unwrap();
```

It's a `cargo build` running inside `cargo test`, which works because Cargo lets go of its build lock before it runs the tests. Cargo reports every file it produced as JSON, and the test takes the one that ends in `.a`. I like this kind of bug less for the fix than for the lesson: a test that passes on one machine has only been tested on one machine.

## Writing the header with cbindgen

cbindgen is bindgen in reverse. It reads a Rust crate and writes the C header, so the two can't drift apart. One setting in its config file makes a big difference for C:

```toml source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/cbindgen/cbindgen.toml#L4-L6
[enum]
# C has no namespaces, so name the constants QUADRANT_FIRST and so on.
rename_variants = "QualifiedScreamingSnakeCase"
```

C has a single global namespace, so a Rust enum's variants can't just become constants called `First` and `Second`. They'd collide with the first other library that had the same idea. With that setting, the generated header reads like something a C programmer wrote:

```c source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/cbindgen/include/geometry.h#L12-L18
typedef enum Quadrant {
  QUADRANT_ON_AXIS,
  QUADRANT_FIRST,
  QUADRANT_SECOND,
  QUADRANT_THIRD,
  QUADRANT_FOURTH,
} Quadrant;
```

The doc comments from the Rust source come along too. Because the point and quadrant types cross the boundary by value, with no pointers involved, the exported functions in this recipe don't need `unsafe` at all. The build script also tells Cargo to regenerate only when the Rust code or the config changes. Otherwise, writing the header would itself count as a change and trigger another rebuild.

## Giving C a handle it can't open

Some Rust values can't be described in C at all. This recipe's word counter is built on a `HashMap`. So C never sees the value, only a pointer to it, and creating and destroying one are a matched pair:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/handle/src/lib.rs#L23-L26
#[unsafe(no_mangle)]
pub extern "C" fn word_counter_new() -> *mut WordCounter {
    Box::into_raw(Box::default())
}
```

Boxing the counter puts it on the heap, and turning the box into a raw pointer hands ownership to whoever holds that pointer, which is now the C program. The header only says that a struct called `WordCounter` exists and never says what's in it. That's enough for C to pass the pointer around, and not enough to allocate one or reach inside.

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/handle/src/lib.rs#L76-L82
pub unsafe extern "C" fn word_counter_free(counter: *mut WordCounter) {
    if !counter.is_null() {
        // SAFETY: the pointer came from `Box::into_raw` in `word_counter_new` and is freed
        // only once, so `Box` can take ownership back and drop it.
        drop(unsafe { Box::from_raw(counter) });
    }
}
```

Freeing reverses it: the pointer becomes a box again, and Rust drops it like any other value. Passing null is allowed, the way it is for C's own `free`. The functions in between check for null before they touch anything, so a null pointer gets an error back instead of a crash. Because this recipe is entirely about ownership, I ran its C program under valgrind as well:

```text
"the" appears 3 times
==212==     in use at exit: 0 bytes in 0 blocks
==212== ERROR SUMMARY: 0 errors from 0 contexts (suppressed: 0 from 0)
```

Zero bytes still in use means every counter the C program created was freed, and zero errors means nothing read or wrote memory after it was freed. That's the promise the safety comments make, checked from the outside by a tool that knows nothing about Rust.

## Keeping panics on the Rust side

The last recipe has a bug on purpose, the kind that's easy to believe in real code. The average of an empty list divides by zero:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/panic/src/lib.rs#L13-L16
pub fn mean(values: &[i32]) -> i32 {
    let sum: i64 = values.iter().map(|&v| i64::from(v)).sum();
    (sum / values.len() as i64) as i32
}
```

In Rust that's a panic. If it reached C, the process would stop on the spot, which is safe but gives the C program no chance to deal with it. So the exported function runs the Rust code inside `catch_unwind`, which turns a panic into an ordinary error value:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/panic/src/lib.rs#L33-L40
match panic::catch_unwind(|| mean(values)) {
    Ok(mean) => {
        // SAFETY: not null, and the caller guarantees it is writable.
        unsafe { out.write(mean) };
        MEAN_OK
    }
    Err(_) => MEAN_PANICKED,
}
```

The C program gets back an error code it can check, and keeps running. The recipe's text adds two caveats. If a build profile sets `panic = "abort"`, there's nothing to catch and this does nothing. And when a panic is supposed to travel through C and back to Rust code that handles it, `extern "C-unwind"` is the tool instead.

## Testing it on two platforms

Everything here was checked on macOS and on Linux. I don't have a Linux machine at my desk, so that meant Colima (`brew install colima docker`) and a small image with the same packages CI installs. The Rust image already has a C compiler; I added libclang for bindgen and valgrind as I needed them. The last run before this post was the workspace's full CI-equivalent test and lint pass: 203 test binaries, all passing.

## Where it is

- [The tracking issue, #945](https://github.com/rust-lang-nursery/rust-cookbook/issues/945), with the rules and the full list
- [The Foreign Function Interface section](https://rust-lang-nursery.github.io/rust-cookbook/ffi.html) of the book, with all nine recipes on its [Calling C](https://rust-lang-nursery.github.io/rust-cookbook/ffi/calling-c.html) and [Calling Rust](https://rust-lang-nursery.github.io/rust-cookbook/ffi/calling-rust.html) pages
- [#328](https://github.com/rust-lang-nursery/rust-cookbook/issues/328), the 2017 discussion, which is worth reading for the reasons it said no

The people in [#328](https://github.com/rust-lang-nursery/rust-cookbook/issues/328) were right that FFI doesn't fit in a snippet. What I found is that one FFI task does, as long as the snippet carries its safety argument with it and comes with a test that actually crosses the boundary.
