---
name: rc-verification
description: Verify a release candidate - signatures, checksums, licences, a clean build and the smoke tests.
tags: [lumen, release]
---
# RC verification

Verify a release candidate before voting.

## 1. Fetch
```
svn co https://dist.example.org/repos/dist/dev/lumen/<version> rc
```

## 2. Signatures and checksums
- `gpg --verify` every `.asc` against the KEYS file
- `shasum -a 512 -c` every `.sha512`

## 3. Licences
Run RAT on the source tarball; any unapproved file is a blocker.
