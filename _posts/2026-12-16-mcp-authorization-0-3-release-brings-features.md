---
layout: post
title: "mcp_authorization 0.3 release brings features"
tags: [ '2026' ]
---

Since Rust's [`mcp_authorization`](https://crates.io/crates/mcp-authorization) is a
port of the ruby [gem](https://github.com/onboardiq/mcp_authorization), it made
sense to update the interface to match.  Getting started involved
documenting the progress made on another language's library and
navigate dependency updates.

[rmcp](https://docs.rs/rmcp) went from 1.4 to 3.15, a pretty major leap in rmcp's development.
Matched the MSRV (1.88) that rmcp requires.  With that update,
output schema generation no longer fails, so an Option is removed
from `shape_output`.  `authorize` never fails open is another major
breaking change in the API.  The [changelog](https://github.com/AndyGauge/mcp_authorization_rust/blob/v0.3.0/CHANGELOG.md)
has the full list.

When creating an [`AuthProvider`](https://docs.rs/mcp-authorization/0.3.0/mcp_authorization/provider/trait.AuthProvider.html), the interface is `async` to match
the README.md examples.  Runtime Provider selection has 
[`BoxAuthProvider`](https://docs.rs/mcp-authorization/0.3.0/mcp_authorization/provider/struct.BoxAuthProvider.html) to pick at runtime.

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
    #[requires("read_post")]
    pub body: String,
}
```

The string is not compile-time enforced.  Renaming the capability
does not cause a build failure.  Now the struct rewritten for version 0.3

```rust
struct Post {
    pub post_id: String,
    pub title: String,
    #[requires(ReadPost)]
    pub body: String,
}
```

same with calls to authorize, the second argument now takes either string
or class names.

version 0.2 leaked data including enum variants, or renamed fields.  Data
was passed through the old barrier, now there's tests to make sure it
can provide that contract.  Unknown keys are rejected by default.

Here's the renamed field.  The gate was stored under the Rust name,
`publish_at`, but serde put `publishAt` in the schema.  Version 0.2 looked
for a property called `publish_at`, didn't find one, and removed nothing:

```rust
#[derive(Deserialize, JsonSchema, AuthSchema)]
#[serde(rename_all = "camelCase")]
struct EditPost {
    post_id: String,
    #[requires("publish_post")]
    publish_at: Option<String>,
}

let reader = AuthContext::empty();
let schema = SchemaShaper::shape_input::<EditPost>(&reader);
// 0.2 properties: postId, publishAt   <- leaked
// 0.3 properties: postId
```

The enum variant leaked because input shaping only removed properties,
and never looked at variants:

```rust
#[derive(Deserialize, JsonSchema, AuthSchema)]
#[serde(tag = "action")]
enum ChangePost {
    Comment { post_id: String, text: String },
    #[requires("publish_post")]
    Publish { post_id: String },
}

let schema = SchemaShaper::shape_input::<ChangePost>(&reader);
// 0.2 variants: Comment, Publish      <- leaked
// 0.3 variants: Comment
```

Those leak the schema.  The values leaked too, because 0.2 checked that
the caller could see the tool and then returned whatever the handler
produced.  Take the `Post` from above as the output of a `read_post`
tool, with `body` as an `Option<String>`, and a handler that forgets to
check:

```rust
Ok(CallToolResult::structured(json!({
    "post_id": "42",
    "title": "Hello",
    "body": "subscribers only",
})))
```

A caller without the `read_post` capability got this `structuredContent`:

```json
// 0.2
{ "post_id": "42", "title": "Hello", "body": "subscribers only" }

// 0.3
{ "post_id": "42", "title": "Hello" }
```

The text copy of the result is stripped the same way.  Going the other
direction, a reader who guesses at `publishAt` and sends it anyway
reached the handler in 0.2.  In 0.3 the handler never runs, and the
error starts with:

```text
edit_post: Unknown parameters: publishAt. Nothing was executed.
Accepted parameters: postId.
```

The message is the same for a gated field as for one that doesn't exist,
so the error doesn't leak the field either.  The
[enforcement tests](https://github.com/AndyGauge/mcp_authorization_rust/blob/v0.3.0/crates/mcp-authorization/tests/enforcement.rs)
cover these along with nested types.

Tool groups was added.  When defining a  tool, using `.group()` to 
build entity-based tools which allows tools to be defined granularly
but exposed as a single tool that takes and produces different messages,
including nested types.

Here are three tools for a blog, presented as one:

```rust
let server = AuthorizedServer::new(Blog)
    .register::<ListPosts, PostList>(
        "list_posts",
        "List posts, newest first",
    )
    .register::<ReadPostInput, Post>("read_post", "Read one post")
    .register::<EditPost, Post>("edit_post", "Edit a post")
    .authorize("edit_post", PublishPost)
    .group("list_posts", "posts")
    .group("read_post", "posts")
    .group("edit_post", "posts")
    .group_summary("posts", "List, read and edit blog posts.")
    .deny_by_default();
```

`tools/list` returns a single `posts_tools`, and it's shaped for the
caller like everything else.  `tool_name` is an enum of only the tools
that caller can use:

```json
// a reader
"tool_name": { "enum": ["list_posts", "read_post"] }

// an editor, with publish_post
"tool_name": { "enum": ["list_posts", "read_post", "edit_post"] }
```

The call names the inner tool and passes its arguments along:

```json
{
  "name": "posts_tools",
  "arguments": {
    "tool_name": "list_posts",
    "arguments": { "tag": "rust" }
  }
}
```

From there it takes the same path as calling `list_posts` directly, so
the group can't be used to get around a gate.  A reader who asks for
`edit_post` through the group gets:

```text
posts_tools: `edit_post` is not a tool in this group. Nothing was
executed. Tools in this group: list_posts, read_post.
```

If a caller can't use any tool in a group, the group isn't listed at all.
There's more in the
[tool groups section of the README](https://github.com/AndyGauge/mcp_authorization_rust/blob/v0.3.0/README.md#tool-groups).

Skills and prompts should avoid referencing variants that may not exist. A level 
of ambiguity inside skills and prompts is resolved by referencing a group and
deferring to that group what the current user can do, in plain terms rather than 
using symbols like `edit_post`.

A feature for [`oauth`](https://docs.rs/mcp-authorization/0.3.0/mcp_authorization/oauth/index.html) and one for `oauth-verify` allows different turn-key
configurations for either external JWTs signed with JWKS, or for database
backed token verification through
[`TokenVerifier`](https://docs.rs/mcp-authorization/0.3.0/mcp_authorization/oauth/trait.TokenVerifier.html).
