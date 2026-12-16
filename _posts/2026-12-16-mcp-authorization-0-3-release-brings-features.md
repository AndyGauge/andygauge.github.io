---
layout: post
title: "mcp_authorization 0.3 release brings features"
tags: [ '2026' ]
---

Since Rust's [`mcp_authorization`] is a port of the ruby [gem], it made
sense to update the interface to match.  Getting started involved
documenting the progress made on another language's library and
navigate dependency updates.

rmcp went from 0.18 to 3.15, a pretty major leap in rmcp's development.
Matched the MSRV (1.88) that rmcp requires.  With that update,
output schema generation no longer fails, so an Option is removed
from `shape_output`.  `authorize` never fails open is another major
breaking change in the API.  

When creating an `AuthProvider`, the interface is `async` to match
the README.md examples.  Runtime Provider selection has 
`BoxAuthProvider` to pick at runtime.

In the original implementation the schemas were shaped, but the
content wasn't stripped of disallowed values.  In 0.3 the values
a function returns will be removed from the output.  This allows
a project using mcp_authorization to rely on that boundary being
enforced.

Caching was added which allows a user with the same capability set 
to reuse the cache, to make a no-TTL cache.  Each request goes through 
a capability matrix phase and when it produces a key, which improves
cache hit ratio over using a user-identifier based key.  A benefit of
calculating the capabiity each request is there's no cache to expire
since a new RBAC grant will produce a new cache key.

In the original port, a Capability defined would have a constant,
static string like this:

```rust
struct ReadPost;
impl Capability for ReadPost {
    const NAME: &'static str = "read_post";
}
```

Later in the code, an input schema would be marked with an authorization:


```rust
struct Post {
    pub post_id: String,
    pub title: String,
    #requires("read_post")]
    pub body: String,
}
```

The string is not compile-time enforced.  Renaming the capability
does not cause a build failure.  Now the struct rewritten for version 0.3

```rust
struct Post {
    pub post_id: String,
    pub: title: String,
    #requires(ReadPost)]
    pub body: String,
}
```

same with calls to authorize, the second argument now takes either string
or class names.

version 0.2 leaked data including enum variants, or renamed fields.  Data
was passed through the old barrier, now there's tests to make sure it
can provide that contract.  Unknown keys are rejected by default.

Tool groups was added.  When defining a  tool, using `.group()` to 
build entity-based tools which allows tools to be defined granularly
but exposed as a single tool that takes and produces different messages,
including nested types.

A feature for `oauth` and one for `oauth-verify` allows different turn-key
configurations for either external JWTs signed with JWKS, or for database
backed token verification.
