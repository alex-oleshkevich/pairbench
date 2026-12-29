import { marked } from "marked";
import assert from "node:assert/strict";
import { test } from "node:test";
import { carried } from "../src/attach.ts";
import { blocks } from "../src/blocks.ts";

marked.setOptions({ gfm: true, breaks: true });
const html = (text: string) => marked.parse(text, { async: false }).replace(/\n+/g, "\n");

const TEXT = `# Title

A [link][one] before its definition.
Second line.

\`\`\`js
const a = 1;

const b = 2;
\`\`\`

~~~~
~~~

still code
~~~~

- one

- two

  more of two

- \`\`\`
  in a list

  still in it
  \`\`\`

1. first
2. second

| a | b |
|---|---|
| 1 | 2 |

> quoted

> quoted again

    indented code

    more of it

[one]: https://example.com "One"
[two]: https://example.com/two

Uses [two].

<pre>
raw

*not emphasis*
</pre>

end`;

test("the parts render as the whole does, at every length of a stream", () => {
  for (let to = 0; to <= TEXT.length; to++) {
    const text = TEXT.slice(0, to);
    const { parts, defs } = blocks(text);
    assert.equal(parts.join("\n"), text);
    assert.equal(html(parts.map((part) => html(defs + part)).join("")), html(text), JSON.stringify(text));
  }
});

test("finished parts stay as they are while the text grows", () => {
  const before = blocks("one\n\n```\na\n\nb\n```\n\ntw").parts;
  assert.equal(before.length, 3);
  assert.deepEqual(blocks("one\n\n```\na\n\nb\n```\n\ntwo\n\nthree").parts.slice(0, 2), before.slice(0, 2));
});

test("the files of a message come back from its images and context", () => {
  const context = "Attached file a.txt: /w/files/abcd1234-a.txt\n\nAttached file b c.log: /w d/files/abcd1234-b c.log\n\nHistory: x\nAttached file z: /w/files/abcd1234-z";
  assert.deepEqual(carried(["/w/files/abcd1234-p.png"], context).map((f) => [f.name, f.path, f.image]), [
    ["p.png", "/w/files/abcd1234-p.png", true],
    ["a.txt", "/w/files/abcd1234-a.txt", false],
    ["b c.log", "/w d/files/abcd1234-b c.log", false],
  ]);
});
