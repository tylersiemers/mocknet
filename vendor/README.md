# Vendored crates

`russh` is the published 0.67.1 crate plus [one patch](russh-paramiko-service-request.patch). The patch answers a repeated `ssh-userauth` service request. Paramiko sends one before every login attempt, and without an answer it times out when it falls back from a key to a password.

The fix is proposed upstream in https://github.com/Eugeny/russh/pull/862.

russh is licensed under the [Apache License 2.0](russh/LICENSE), not under MockNet's MIT license.

To drop this copy once an official release has the fix, delete `vendor/`, remove `[patch.crates-io]` and `exclude` from the root `Cargo.toml`, and run the client tests.
