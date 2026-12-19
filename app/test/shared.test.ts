// `npm test`: the pieces that read what a model is writing as it writes it.
import assert from "node:assert/strict";
import { test } from "node:test";

import { partialStrings } from "../shared/partial.ts";
import { routeMatches, routeOf, touchOf } from "../shared/touch.ts";

test("a tool call's fields read as they stream", () => {
  assert.deepEqual(partialStrings(""), {});
  assert.deepEqual(partialStrings('{"path": "src/a.ts", "old_string": "x'), { path: "src/a.ts", old_string: "x" });
  // escapes, including a \u sequence split across chunks
  assert.deepEqual(partialStrings('{"new_string": "a\\n\\"b\\" \\u00e9'), { new_string: 'a\n"b" é' });
  assert.deepEqual(partialStrings('{"new_string": "caf\\u00'), { new_string: "caf" });
  // non-string fields are passed over
  assert.deepEqual(partialStrings('{"replace_all": true, "limit": 20, "path": "b.ts"}'), { path: "b.ts" });
  assert.deepEqual(partialStrings('{"edits": [{"x": "y"}], "file_path": "c.ts", "content": "hi'), { file_path: "c.ts", content: "hi" });
});

test("an edit names what a person would see on the page", () => {
  const touch = touchOf(
    "app/pricing/page.tsx",
    `<h1 className="text-4xl font-semibold">Simple pricing</h1><Button>Start free</Button>`,
    `<h1 className="text-4xl">Pricing</h1>`,
  );
  assert.ok(touch.texts.includes("Simple pricing"), String(touch.texts));
  assert.ok(touch.texts.includes("Start free"), String(touch.texts));
  // a class list is classes, never words
  assert.ok(!touch.texts.some((t) => t.includes("text-4xl")), String(touch.texts));
  assert.ok(touch.classes.includes("font-semibold"));
  assert.equal(touch.route, "/pricing");
  // code is not text
  assert.deepEqual(touchOf("a.ts", `const total = items.reduce((a, b) => a + b, 0);`).texts, []);
});

test("files map to the pages they draw", () => {
  assert.equal(routeOf("src/app/page.tsx"), "/");
  assert.equal(routeOf("app/(marketing)/about/page.tsx"), "/about");
  assert.equal(routeOf("app/blog/[slug]/page.tsx"), "/blog/[slug]");
  assert.equal(routeOf("pages/index.tsx"), "/");
  assert.equal(routeOf("pages/settings/profile.tsx"), "/settings/profile");
  assert.equal(routeOf("pages/api/hello.ts"), undefined);
  assert.equal(routeOf("src/routes/shop/+page.svelte"), "/shop");
  assert.equal(routeOf("src/components/Button.tsx"), undefined);
  assert.ok(routeMatches("/blog/[slug]", "/blog/hello-world"));
  assert.ok(!routeMatches("/blog/[slug]", "/blog"));
  assert.ok(routeMatches("/", "/"));
});
