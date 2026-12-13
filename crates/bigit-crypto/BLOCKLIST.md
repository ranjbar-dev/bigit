# Password screening data

`blocked.sha256` contains 100,000 sorted binary SHA-256 digests derived from the [SecLists top 100,000 breached password dataset](https://github.com/danielmiessler/SecLists/blob/9cfd326edb28835f4f3413dfc3532063b483be10/Passwords/Common-Credentials/xato-net-10-million-passwords-100000.txt). The MIT license is included in `SecLists-LICENSE`. Each digest covers the UTF-8 line without its terminator. This file is for local password rejection only. User password hashes use Argon2id and a fresh random salt.
