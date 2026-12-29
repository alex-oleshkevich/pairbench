import assert from "node:assert/strict";
import { test } from "node:test";
import { spoken, written } from "../src/md.ts";

const html = (text: string) => spoken.parse(text, { async: false });

test("HTML in markdown is shown as text", () => {
  assert.equal(html("use Vec<String> or <Button onClick>"), "<p>use Vec&lt;String&gt; or &lt;Button onClick&gt;</p>\n");
  assert.equal(html("<img src=x onerror=alert(1)>"), "<p>&lt;img src=x onerror=alert(1)&gt;</p>");
  assert.equal(html("<div>\n<b>a</b>\n</div>"), "<p>&lt;div&gt;<br>&lt;b&gt;a&lt;/b&gt;<br>&lt;/div&gt;</p>");
});

test("code is escaped once", () => {
  assert.equal(html("`Vec<String>`"), "<p><code>Vec&lt;String&gt;</code></p>\n");
  assert.equal(html("```\n<img src=x> &amp;\n```"), "<pre><code>&lt;img src=x&gt; &amp;amp;\n</code></pre>\n");
});

test("a page keeps its HTML, hides its comments and shows tags that mean nothing", () => {
  const page = (text: string) => written.parse(text, { async: false });
  assert.equal(page("a <!-- hidden --> <kbd>K</kbd> Vec<String>"), "<p>a  <kbd>K</kbd> Vec&lt;String></p>\n");
  assert.equal(page("<details>\n<summary>More</summary>\n</details>"), "<details>\n<summary>More</summary>\n</details>");
  assert.equal(page("<!-- all\nof it -->"), "");
});

test("a done task differs from one to do", () => {
  assert.match(spoken.parse("- [ ] a\n- [x] b", { async: false }), /☐ a[^]*☑ b/);
});
