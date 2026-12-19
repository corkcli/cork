import { build } from "vite";
import { bundleOnce } from "./bundle.mjs";

await build({ logLevel: "warn" });
await bundleOnce(false);
console.log("built dist/ and dist-electron/");
