---
layout: post
section-type: post
title: "Writing unsafe Rust"
description: "Nine small examples of calling C from Rust and Rust from C, and what each one teaches about keeping unsafe code honest."
tags: [ '2026', 'rust', 'rust-cookbook', 'ffi', 'open-source', 'tutorial' ]
---

**TL;DR:** Rust can call C, and C can call Rust. The name for that is foreign function interface, FFI. The compiler can't check the C side, so the Rust side must say what it's promising. I wrote nine examples for the [Rust Cookbook](https://rust-lang-nursery.github.io/rust-cookbook/ffi.html), a collection of small tested recipes. Each one is a real crate that CI builds and runs, C included. Here is the code worth remembering, and the lesson in each piece.

## The ground rules

The keyword is `unsafe`, and it's a signature. It means "the compiler can't verify this, and I'm vouching for it."

Rust checks who owns a value, how long it lives, and whether two things can write to it at once. None of that crosses into C. A C function takes a pointer. Nothing says how big the memory behind it is. Nothing says who frees it. So somebody signs.

C asks you to be careful. Rust asks you to write it down. Three habits run through all nine examples:

- Each `unsafe` block has a `SAFETY:` comment that says which promise makes it sound.
- The unsafe code sits behind a safe function, so nothing else in the program touches it.
- A test crosses the boundary for real, by compiling and running C.

## Calling C: the host name

The smallest real call asks the C library for the machine's host name:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/libc/src/bin/hostname.rs#L7-L13
let mut buf = [0u8; 256];
// SAFETY: `buf` is valid for writes of `buf.len()` bytes for the
// whole call, and `gethostname` writes no more than the length it
// is given.
let rc =
  unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) };
if rc != 0 {
  // C functions report what went wrong through `errno`, which
  // this reads.
  return Err(io::Error::last_os_error());
```

**The lesson:** C doesn't allocate for you. You hand it a buffer and a size, and it fills what fits. When it fails, it returns a nonzero code and leaves the reason in a global called `errno`. The comment is the part that matters, because it names the promise exactly. The buffer is that big, and it stays that big for as long as C is writing into it.

Reading the result back is where older code signs a second time. It adds another `unsafe` block and trusts C to have ended the string with a zero byte. We don't have to:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/libc/src/bin/hostname.rs#L16-L18
let name = CStr::from_bytes_until_nul(&buf)
  .map_err(|_| {
    io::Error::new(
      io::ErrorKind::InvalidData,
      "host name is not terminated",
    )
  })?;
Ok(name.to_string_lossy().into_owned())
```

**The lesson:** don't trust C to have done its part. A name that fills the whole buffer may arrive with no terminator. Trusting code reads past the end. This code returns an error.

## Passing the program's arguments

Many C libraries want `argc` and `argv` at startup. C receives only raw pointers, so everything they point at must outlive the call. That makes `argv` the interesting one to build:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/argv/src/main.rs#L12-L19
struct CArgs {
  argc: c_int,
  /// Owns each argument as NUL-terminated bytes, which C may read
  /// or write. Only `argv` reads it, through the pointers.
  _strings: Vec<Vec<u8>>,
  /// Pointers into `strings`, followed by a NULL.
  argv: Vec<*mut c_char>,
}
```

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/argv/src/main.rs#L29-L31
let mut argv: Vec<*mut c_char> =
  strings.iter_mut().map(|s| s.as_mut_ptr().cast()).collect();
argv.push(ptr::null_mut());
```

**The lesson:** one struct owns both the bytes and the pointers to them, so the bytes can't be freed while C might still read them. Rust never reads the `_strings` field. It exists to own memory. Moving the vector into the struct is fine, because a move copies only the vector's small header (pointer, length, capacity). The bytes stay where they are. The last line adds the null pointer that tells C where the array ends.

## Letting C call back into Rust

C's `qsort` sorts anything, as long as you give it a function that compares two elements. C has no generics, so it passes them as untyped pointers. Rust has generics:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/libc/src/bin/qsort.rs#L5-L10
unsafe extern "C" fn compare<T: Ord>(
  a: *const c_void,
  b: *const c_void,
) -> c_int {
  // SAFETY: `c_sort` only gives `qsort` a slice of `T`, so every
  // pointer it passes here points at a valid, aligned `T`.
  let (a, b) = unsafe { (&*a.cast::<T>(), &*b.cast::<T>()) };
  a.cmp(b) as c_int
}
```

**The lesson:** the compiler makes one copy of this function per type. Sort numbers, then sort strings, and C gets two callbacks that each know exactly what they're looking at. The safety argument lives one level up. The safe `c_sort` wrapper only ever passes a slice of `T`. That is why the casts hold.

## Generating the declarations

Declaring C functions by hand works until someone changes the header. `bindgen` reads the header during the build and writes the Rust side for you:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/bindgen/build.rs#L8-L14
bindgen::Builder::default()
  .header("src/geometry.h")
  // Only what this header declares, not everything it includes.
  .allowlist_file("src/geometry.h")
  .rust_edition(bindgen::RustEdition::Edition2024)
  // Rerun this script when the header changes.
  .parse_callbacks(Box::new(bindgen::CargoCallbacks::new()))
```

**The lesson:** three settings do the work. The allowlist stops bindgen from translating half the system headers. The edition makes it emit `unsafe extern` blocks, so generated code follows the same rules as yours. The callback makes Cargo rerun this when the header changes, so the bindings can't quietly go stale.

My favorite part is a check bindgen writes for every struct:

```rust
const _: () = {
  ["Size of Point"][::std::mem::size_of::<Point>() - 16usize];
  ["Alignment of Point"][::std::mem::align_of::<Point>() - 8usize];
  ["Offset of field: Point::x"]
    [::std::mem::offset_of!(Point, x) - 0usize];
  ["Offset of field: Point::y"]
    [::std::mem::offset_of!(Point, y) - 8usize];
};
```

Each line indexes a one-element array, and the index is the difference between what Rust thinks and what the C compiler reported. Zero is the only index that works. If the two disagree about a struct's size, alignment or field position, the index is out of range or the subtraction underflows. The crate does not compile.

A layout bug used to be a corrupted value at runtime. Now it's a build error.

## Using a `-sys` crate

Most FFI on crates.io lives in `-sys` crates. They link a C library, declare its functions exactly as C has them, and stop there. Nothing is safe yet. The safe layer is yours to write. Here it is for zlib's checksum:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/libz/src/main.rs#L14-L21
let mut crc = 0;
// zlib takes the length as a 32-bit `uInt`, so feed it larger
// inputs in pieces.
for chunk in data.chunks(uInt::MAX as usize) {
  // SAFETY: `chunk` is valid for reads of `chunk.len()` bytes,
  // which fits in a `uInt`.
  crc = unsafe { crc32(crc, chunk.as_ptr(), chunk.len() as uInt) };
}
// A CRC-32 always fits in 32 bits, even though zlib returns it in
// a C `unsigned long`.
crc as u32
```

**The lesson:** C's integer types aren't Rust's. A slice can be longer than a 32-bit length can count, and `as` truncates silently. The function would checksum less data than you gave it and report no error. So feed it pieces that each fit. Now the conversion is safe, and the comments say why.

## Exporting a Rust function to C

Now C is the caller. That takes an attribute and a guard:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/export/src/lib.rs#L16-L27
#[unsafe(no_mangle)]
pub unsafe extern "C" fn count_words(text: *const c_char) -> c_int {
  if text.is_null() {
    return -1;
  }
  // SAFETY: the caller promises a valid NUL-terminated string,
  // as documented above.
  let text = unsafe { CStr::from_ptr(text) };
  match text.to_str() {
    Ok(text) => {
      c_int::try_from(word_count(text)).unwrap_or(c_int::MAX)
    }
    Err(_) => -1,
  }
}
```

**The lesson:** keep the boundary thin. `no_mangle` keeps the function's name exactly `count_words` so C's linker can find it. The `unsafe(...)` around it is another signature. You're promising that nothing else exports that name. The function turns away null and invalid UTF-8, then hands a plain `&str` to `word_count`. That one is ordinary Rust. It doesn't know C exists.

## The bug in my own test

To check that C can really use this, a test compiles a C program against the Rust library. My first version looked for the `.a` file next to the test binary. It passed on my Mac. It failed in a clean Linux container.

`cargo test` never builds that file. The one my test found was left over from a command I'd run by hand earlier. I was testing my own leftovers.

So the test now builds the library and asks Cargo where it went:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/export/tests/c_program.rs#L55-L59
let output = Command::new(env!("CARGO"))
  .args(["build", "--quiet", "--lib", "--message-format=json"])
  .args(["--package", env!("CARGO_PKG_NAME")])
  .output()
  .unwrap();
```

**The lesson:** a test that passes on one machine has been tested on one machine. Cargo lists every file it produced as JSON, and the test takes the one ending in `.a`.

## Writing the C header from Rust

`cbindgen` is bindgen in reverse. It reads your Rust and writes the header, so the two can't drift apart. One setting matters a lot for C:

```toml source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/cbindgen/cbindgen.toml#L4-L6
[enum]
# C has no namespaces, so name the constants QUADRANT_FIRST and so on.
rename_variants = "QualifiedScreamingSnakeCase"
```

```c source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/cbindgen/include/geometry.h#L12-L18
typedef enum Quadrant {
  QUADRANT_ON_AXIS,
  QUADRANT_FIRST,
  QUADRANT_SECOND,
  QUADRANT_THIRD,
  QUADRANT_FOURTH,
} Quadrant;
```

**The lesson:** C has one global namespace. Variants called `First` and `Second` would collide with the next library that had the same idea. The prefix prevents that, and the header reads like C. These types cross the boundary by value, with no pointers, so there's no `unsafe` block and no promise for the caller to keep. The only signature left is the one on `no_mangle`.

## A handle C can't open

Some Rust values can't be described in C. This counter wraps a `HashMap`, so C only ever holds a pointer to it. Creating one and freeing one are a matched pair:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/handle/src/lib.rs#L23-L26
#[unsafe(no_mangle)]
pub extern "C" fn word_counter_new() -> *mut WordCounter {
  Box::into_raw(Box::default())
}
```

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/handle/src/lib.rs#L76-L82
pub unsafe extern "C" fn word_counter_free(
  counter: *mut WordCounter,
) {
  if !counter.is_null() {
    // SAFETY: the pointer came from `Box::into_raw` in
    // `word_counter_new` and is freed only once, so `Box` can
    // take ownership back and drop it.
    drop(unsafe { Box::from_raw(counter) });
  }
}
```

**The lesson:** `Box::into_raw` hands ownership to whoever holds the pointer. Now that's the C program. `Box::from_raw` takes it back, and Rust drops the value normally. The header says only that a struct called `WordCounter` exists. C can pass it around. C cannot look inside.

Freeing it exactly once is C's promise to keep, so I checked from outside and ran the C program under valgrind. Nothing leaked. Nothing was touched after it was freed.

<details class="more" id="verify-with-valgrind">
<summary>Expand for more info: reproduce this check yourself</summary>

This check doesn't trust the Rust code. That is the point. Valgrind runs the finished C program and watches every `malloc`, `free`, read and write on the heap, so it judges the library by what happens there. The crate already has a `cargo test` that builds and runs the same program, but that test only checks that the answer is 3. A leak would still pass it.

Valgrind doesn't support current macOS, so this runs on Linux. On a Mac, Docker gives you a throwaway Linux machine. A stray file already fooled one of my tests, so start with an empty one:

```sh
docker run --rm -it rust:1-bookworm bash
```

Inside it, install valgrind, fetch the cookbook, and build the Rust library as a static archive. Then compile [the C program](https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/handle/c/main.c) against it. `-g` keeps line numbers in the report:

```sh
apt-get update && apt-get install -y valgrind
git clone --depth 1 \
  https://github.com/rust-lang-nursery/rust-cookbook.git
cd rust-cookbook
cargo build --release -p ffi-handle
cc -g crates/ffi/handle/c/main.c \
  -I crates/ffi/handle/include \
  target/release/libffi_handle.a \
  -lgcc_s -lutil -lrt -lpthread -lm -ldl -lc \
  -o /tmp/word_counter
```

Then run it under valgrind. `--leak-check=full` lists each leaked block. `--error-exitcode=1` makes any finding fail the command, so a CI job can use it:

```sh
valgrind --leak-check=full --error-exitcode=1 /tmp/word_counter
```

I ran this on 8 December 2026 against cookbook commit `030e787` with Valgrind 3.19.0. I removed the start-up banner and the `==pid==` prefix valgrind puts on each line. This is what was left:

```text
"the" appears 3 times
HEAP SUMMARY:
    in use at exit: 0 bytes in 0 blocks
  total heap usage: 12 allocs, 12 frees, 4,596 bytes allocated

All heap blocks were freed -- no leaks are possible

ERROR SUMMARY: 0 errors from 0 contexts (suppressed: 0 from 0)
```

- `"the" appears 3 times` is the C program's own output, so it ran to the end.
- `12 allocs, 12 frees` counts every block on the heap, whether `printf` or Rust's `HashMap` and its strings allocated it. Each one has a matching free.
- `in use at exit: 0 bytes` is the same fact from the other side. Nothing is left.
- `0 errors` means no invalid reads or writes, no use after free and no double free.

**Prove the check can fail.** A clean report means something only if a broken program gets a dirty one. I broke the C program three ways and ran each under the same command. Valgrind caught all three, with exit code 1.

Leave out `word_counter_free(counter)` and everything Rust allocated for the counter leaks. C held one pointer. It lost 343 bytes in 7 blocks:

```text
HEAP SUMMARY:
    in use at exit: 343 bytes in 7 blocks
  total heap usage: 12 allocs, 5 frees, 4,596 bytes allocated

343 (48 direct, 295 indirect) bytes in 1 blocks are
definitely lost in loss record 4 of 4
   at 0x48417B4: malloc (vg_replace_malloc.c:381)
   by 0x11F3B9: word_counter_new (in /tmp/no_free)
   by 0x11E725: main (no_free.c:5)
```

Call `word_counter_:get` after the free and it reads memory Rust already dropped. The trace crosses the boundary. The bad read is inside the Rust method, and the free and the allocation both point at lines of C:

```text
Invalid read of size 8
   at 0x11EE3C: <ffi_handle::WordCounter>::count
   by 0x11F36F: word_counter_get (in /tmp/use_after)
   by 0x11E777: main (use_after.c:8)
 Address 0x4a5b058 is 24 bytes inside a block of size 48 free'd
   at 0x484417B: free (vg_replace_malloc.c:872)
   by 0x11E761: main (use_after.c:8)
 Block was alloc'd at
   at 0x48417B4: malloc (vg_replace_malloc.c:381)
   by 0x11F3C9: word_counter_new (in /tmp/use_after)
   by 0x11E725: main (use_after.c:5)
```

Calling `word_counter_free` twice is the third. Valgrind reports invalid reads inside `word_counter_free`, because `Box::from_raw` is being asked to take back memory it has already released. The `SAFETY` comment promises the pointer "is freed only once." C is the only side that can break that promise.

Valgrind sees only what this one run did. A clean report shows that this sequence of calls is sound, not every possible order of calls. On a Mac, Apple's `leaks` tool and the compiler's AddressSanitizer (`-fsanitize=address`) look for the same mistakes, but their output doesn't match valgrind's line for line.

</details>

## Keeping panics out of C

A panic is how Rust reports a bug. This average divides by zero when the list is empty:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/panic/src/lib.rs#L13-L16
pub fn mean(values: &[i32]) -> i32 {
  let sum: i64 = values.iter().map(|&v| i64::from(v)).sum();
  (sum / values.len() as i64) as i32
}
```

If that panic reached C, the process would stop on the spot. So the exported function catches it and returns an error code:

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

**The lesson:** a boundary needs an error convention both languages understand. There are two caveats. With `panic = "abort"` in the build profile, there's nothing to catch. And a panic meant to travel through C and back into Rust needs `extern "C-unwind"`.

## What carries over

Every example is checked on macOS and Linux, with the Linux run in a container. The pattern is the same each time. Keep the unsafe part small. Write down the promise that makes it sound. Test it from the other side. The full set is in the book's [Foreign Function Interface section](https://rust-lang-nursery.github.io/rust-cookbook/ffi.html).

`unsafe` is a signature. Write down what you signed.
