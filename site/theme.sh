#!/bin/sh
# Gets the Harbor theme, which is not on npm. A new commit here is a new theme.
set -eu
cd "$(dirname "$0")"
commit=a911dd7f732917574dc911b30394021cd431713c
[ -d .harbor/.git ] || git clone --quiet --filter=blob:none https://github.com/rslib/misc .harbor
git -C .harbor fetch --quiet origin
git -C .harbor checkout --quiet --detach "$commit"
npm ci --prefix .harbor/starlight-harbor --no-audit --no-fund
