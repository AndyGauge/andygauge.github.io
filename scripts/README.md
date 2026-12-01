Building, serving, and new posts live in the Rust generator:

    cargo run --release -p site -- build          # -> _site/
    cargo run --release -p site -- serve          # http://localhost:4000, rebuilds on change
    cargo run --release -p site -- new "Title"    # scaffold _posts/<today>-<slug>.md

Booklog QR codes are generated from each entry's URL during the build
(crates/site/src/books.rs); there's nothing to run by hand.
