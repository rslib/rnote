#!/bin/sh
# Gets the Harbor theme, which is not on npm. A new commit here is a new theme.
set -eu
cd "$(dirname "$0")"
commit=3e55626182b8f3805aeec802a662d98e8c8c5982
[ -d .harbor/.git ] || git clone --quiet --filter=blob:none https://github.com/rslib/misc .harbor
git -C .harbor fetch --quiet origin
git -C .harbor checkout --quiet --detach "$commit"
npm ci --prefix .harbor/starlight-harbor --no-audit --no-fund
