# What is copied, and from where

## rattle-tls

- Source: https://github.com/mikekelly/rattle-tls, commit 567e6298e11c144d9b6435052f9f78b94fbc1026.
- Copyright (c) 2026 Mike Kelly, MIT licence: `rattle-tls/LICENSE`. Its `NOTICE` names the Verilith project, whose
  decomposition the copied file follows.
- What it is for: the statement of AES-256 that the contracts of `aes` cite. A reader has to trust it like our own
  specifications. No code of that project runs here.
- Checked before copying: each definition was read beside FIPS 197 (2023), and run on the vectors of NIST and on random
  blocks beside OpenSSL.

| File | From | SHA-256 |
|---|---|---|
| `rattle-tls/specs/Aes.antt` | `fips197/specs/Aes.antt`, unchanged | 138caac0a01ef1c39082fbfecc8be46f4f07cdfe0be65f9c2b2b3624376a3700 |
| `rattle-tls/LICENSE` | `LICENSE`, unchanged | 39915f9258592c2a91c3cc50e902f50d0da911431b17eaec38380385835c13d1 |
| `rattle-tls/NOTICE` | `NOTICE`, unchanged | 8c686f705c940aa05ff2be990c747816bf9977d97d7bff39c915191152ae4f3e |

The other files in `rattle-tls/` are ours. The comments of the copied file name `lemmas/Sbox.antt` and
`third_party/verilith/`, which are not copied.

Code that is ported to Rattle and not copied names its source at the top of its own file.
