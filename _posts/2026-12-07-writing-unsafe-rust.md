---
layout: post
section-type: post
title: "Writing unsafe Rust"
description: "Nine small examples of calling C from Rust and Rust from C, and what each one teaches about keeping unsafe code honest."
tags: [ '2026', 'rust', 'rust-cookbook', 'ffi', 'open-source', 'tutorial' ]
---

**TL;DR** — Rust can call C and be called by it. That's called FFI, for foreign function interface, and the compiler can't check the C side, so the Rust code has to say what it's promising. I wrote nine examples for the [Rust Cookbook](https://rust-lang-nursery.github.io/rust-cookbook/ffi.html), a collection of small tested recipes. Each one is a real crate that CI builds and runs, C included. These are the pieces of code worth remembering and the lesson in each.

## The ground rules

Rust checks a lot for you: who owns a value, how long it lives, whether two things can write to it at once. When you call C, none of that crosses the boundary. A C function takes a pointer, and nothing says how big the memory behind it is or who frees it. So you write `unsafe`, which means "the compiler can't verify this, and I'm vouching for it."

Every example follows three habits:

- Each `unsafe` block has a `SAFETY:` comment saying which promise makes it sound.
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

**The lesson:** C doesn't allocate for you. You hand it a buffer and a size, it fills what fits, and it reports failure with a return code and a global called `errno`. The comment is the important part, because it names exactly what we promise: the buffer really is that big, for as long as C is writing into it.

Reading the result back is where older code adds a second `unsafe` block and trusts C to have ended the string with a zero byte. We don't have to:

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

**The lesson:** don't trust C to have done its part. If the name filled the whole buffer, the terminator may be missing, and this returns an error instead of reading past the end.

## Passing the program's arguments

Many C libraries want `argc` and `argv` at startup. Building `argv` is the interesting part, because C receives only raw pointers, so everything they point at has to outlive the call:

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

**The lesson:** one struct owns both the bytes and the pointers to them, so the bytes can't be freed while C might still read them. The `_strings` field is never read in Rust. It exists only to own memory. Moving the vector into the struct is fine, because a move copies only the vector's small header (pointer, length, capacity), and the bytes stay where they are. The last line adds the null pointer that tells C where the array ends.

## Letting C call back into Rust

C's `qsort` sorts anything, as long as you give it a function that compares two elements. It passes them as untyped pointers, because C has no generics. Rust does:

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

**The lesson:** the compiler makes one copy of this function per type, so sorting numbers and sorting strings hand C two callbacks that each know exactly what they're looking at. The safety argument lives one level up: the safe `c_sort` wrapper only ever passes a slice of `T`, which is why the casts here hold.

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

**The lesson:** a few settings decide whether this is pleasant. The allowlist stops bindgen from translating half the system headers. The edition makes it emit `unsafe extern` blocks, so generated code follows the same rules as yours. The callback makes Cargo rerun this when the header changes, so the bindings can't quietly go stale.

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

Each line indexes a one-element array with the difference between what Rust thinks and what the C compiler reported. If they disagree about a struct's size, alignment or field position, the index is out of range or the subtraction underflows, and the crate stops compiling. A layout bug becomes a build error instead of a corrupted value at runtime.

## Using a `-sys` crate

Most FFI on crates.io lives in `-sys` crates. They link a C library and declare its functions exactly as C has them, without making anything safe. The safe layer is yours to write. Here it is for zlib's checksum:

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

**The lesson:** C's integer types aren't Rust's. A slice can be longer than a 32-bit length, and `as` would silently truncate it, so the function would checksum less data than you gave it, with no error. Feeding it pieces that each fit makes the conversion safe, and the comments say why.

## Exporting a Rust function to C

Going the other way takes an attribute and a guard:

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

**The lesson:** keep the boundary thin. `no_mangle` keeps the function's name exactly `count_words` so C's linker can find it, and the `unsafe(...)` form is you promising nothing else exports that name. The function turns away null and invalid UTF-8, then hands a plain `&str` to `word_count`, which is ordinary Rust that doesn't know C exists.

## The bug in my own test

To check that C can really use this, a test compiles a C program against the Rust library. My first version looked for the `.a` file next to the test binary, and passed on my Mac. It failed in a clean Linux container. `cargo test` never builds that file. The one my test found was left over from a command I'd run by hand earlier.

So the test now builds the library and asks Cargo where it went:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/export/tests/c_program.rs#L55-L59
let output = Command::new(env!("CARGO"))
  .args(["build", "--quiet", "--lib", "--message-format=json"])
  .args(["--package", env!("CARGO_PKG_NAME")])
  .output()
  .unwrap();
```

**The lesson:** a test that passes on one machine has only been tested on one machine. Cargo lists every file it produced as JSON, and the test takes the one ending in `.a`.

## Writing the C header from Rust

`cbindgen` is bindgen in reverse: it reads your Rust and writes the header, so the two can't drift apart. One setting matters a lot for C:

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

**The lesson:** C has one global namespace, so variants called `First` and `Second` would collide with the next library that had the same idea. Prefixing them makes the header read like C. And since these types cross the boundary by value, with no pointers, the exported functions need no `unsafe` at all.

## A handle C can't open

Some Rust values can't be described in C. This counter wraps a `HashMap`, so C only ever holds a pointer to it, and creating and freeing one are a matched pair:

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

**The lesson:** `Box::into_raw` hands ownership to whoever holds the pointer, now the C program, and `Box::from_raw` takes it back so Rust drops the value normally. The header says only that a struct called `WordCounter` exists, which is enough for C to pass it around and not enough to look inside. I ran the C program under valgrind to check the promise from outside. Nothing leaked, and nothing was touched after it was freed.

<details class="more" id="verify-with-valgrind">
<summary>Expand for more info: reproduce this check yourself</summary>

The point of this check is that it doesn't trust the Rust code. Valgrind runs the finished C program and watches every `malloc`, `free`, read and write on the heap, so it judges the library only by what the C side does to it. The crate already has a `cargo test` that builds and runs the same program, but that test only checks that the answer is 3. A leak would still pass it.

Valgrind doesn't support current macOS, so this runs on Linux. On a Mac, Docker gives you a throwaway Linux machine. Start one with nothing in it, so a stray file on your own machine can't make the check pass:

```sh
docker run --rm -it rust:1-bookworm bash
```

Inside it, install valgrind, fetch the cookbook, build the Rust library as a static archive, and compile [the C program](https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/handle/c/main.c) against it. `-g` keeps line numbers in the report:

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

Then run it under valgrind. `--leak-check=full` lists each leaked block, and `--error-exitcode=1` makes any finding fail the command, so a CI job can use it:

```sh
valgrind --leak-check=full --error-exitcode=1 /tmp/word_counter
```

This is what I got, run on 8 December 2026 against cookbook commit `030e787` with Valgrind 3.19.0. I removed the `==pid==` prefix valgrind puts on each line, and the start-up banner:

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
- `in use at exit: 0 bytes` is the same fact from the other side: nothing is left.
- `0 errors` means no invalid reads or writes, no use after free and no double free.

**Prove the check can fail.** A clean report only means something if a broken program gets a dirty one. I broke the C program three ways and ran each under the same command. All three were caught, with exit code 1.

Leaving out `word_counter_free(counter)` leaks everything Rust allocated for the counter, though C only ever held one pointer:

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

Calling `word_counter_get` after the free reads memory Rust already dropped. The trace crosses the boundary, with the bad read inside the Rust method and the free and the allocation both pointing at lines of C:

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

Calling `word_counter_free` twice is the third: valgrind reports invalid reads inside `word_counter_free`, because `Box::from_raw` is being asked to take back memory it has already released. That is the "freed only once" promise in the `SAFETY` comment, and C is the only side that can break it.

One limit: valgrind only sees what this one run did. A clean report shows this sequence of calls is sound, not every possible order of calls. On a Mac, Apple's `leaks` tool and the compiler's AddressSanitizer (`-fsanitize=address`) look for the same mistakes, but their output doesn't match valgrind's line for line.

</details>

## Keeping panics out of C

A panic is how Rust reports a bug, such as this average of an empty list, which divides by zero:

```rust source=https://github.com/rust-lang-nursery/rust-cookbook/blob/master/crates/ffi/panic/src/lib.rs#L13-L16
pub fn mean(values: &[i32]) -> i32 {
  let sum: i64 = values.iter().map(|&v| i64::from(v)).sum();
  (sum / values.len() as i64) as i32
}
```

If that panic reached C, the process would stop on the spot. So the exported function catches it and returns an error code instead:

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

**The lesson:** a boundary needs an error convention both languages understand. Two caveats: with `panic = "abort"` in the build profile there's nothing to catch, and a panic meant to travel through C back into Rust needs `extern "C-unwind"` instead.

## What carries over

Every example is checked on macOS and Linux, with the Linux run in a container. The pattern is the same each time: keep the unsafe part small, write down the promise that makes it sound, and test it from the other side. The full set is in the book's [Foreign Function Interface section](https://rust-lang-nursery.github.io/rust-cookbook/ffi.html).
