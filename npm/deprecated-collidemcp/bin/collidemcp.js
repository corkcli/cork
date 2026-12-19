#!/usr/bin/env node
// collidemcp is now collide-cli. This last version of the old name says so
// once, on stderr (so piped output stays clean), and runs collide-cli with
// the same arguments: `npx collidemcp` in old docs and scripts keeps working.

"use strict";

if (!process.env.COLLIDE_NO_RENAME_NOTICE) {
  console.error("Collide: the collidemcp package is now collide-cli. Use `npx collide-cli` from now on; this one forwards to it.");
}

require("collide-cli/bin/collide-cli.js");
