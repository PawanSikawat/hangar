---
name: pr-checks
description: Check a pull request before reviewing it - the tests, lint, licence headers and a clean build.
tags: [lumen, review]
---
# Pull-request checks

Check a pull request before writing the review.

## 1. Fetch
```
git fetch origin pull/<number>/head:pr-<number> && git checkout pr-<number>
```

## 2. Tests and lint
- `make test` must pass
- `make lint` must be clean

## 3. Licence headers
Every new source file carries the project's licence header; a missing one is a finding.
