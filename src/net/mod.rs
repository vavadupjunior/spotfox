//! Native network layer: reimplements the Windows desktop client's network
//! behavior, without librespot or any protocol library.
//!
//! | Module        | Role                                                      |
//! |---------------|-----------------------------------------------------------|
//! | `pb`          | protobuf (wire format) reading/writing                    |
//! | `codec`       | base64, base62 (identifiers), hexadecimal                 |
//! | `sha1`        | SHA-1 for hashcash challenges                             |
//! | `inflate`     | gzip/DEFLATE for dealer messages                          |
//! | `session`     | device-id, client-token, login5, apresolve                |
//! | `spclient`    | authenticated HTTP transport + pathfinder                 |
//! | `metadata`    | `extended-metadata` / `metadata/4`                        |
//! | `library`     | rootlist, playlist/v2, collection/v2, recently-played     |
//! | `edit`        | writes: playlists, rootlist, socialgraph                  |
//! | `pathfinder`  | GraphQL: search, artist, top                              |
//! | `dealer`      | real-time WebSocket (RFC 6455 over TLS)                   |
//! | `connect`     | connect-state: cluster, queue, commands                   |

pub mod codec;
pub mod connect;
pub mod dealer;
pub mod edit;
pub mod inflate;
pub mod library;
pub mod metadata;
pub mod pathfinder;
pub mod pb;
pub mod profile;
pub mod selftest;
pub mod session;
pub mod sha1;
pub mod spclient;
