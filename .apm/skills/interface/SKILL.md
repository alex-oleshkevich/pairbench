---
name: interface
description: What may stand on a Pairbench screen, how it is worded, and how the web, desktop and Android clients stay the same. Use for any change a person sees, and for a design or wording review.
---

# Interface

The owner wants it dense like Zed, professional, and clear without explanation. Section 4 of the plan (Denrei page «Pairbench: план») holds the seven rules and the sizes; `docs/mockups` holds the screens. The web client is the model for the other two.

For each element, in this order:

1. **Is it needed?** A person acts on it now, or it goes into a menu or the palette. A permanent element replaces another one.
2. **Is it plain?** Someone who sees it for the first time knows what it is, what a press will do and what has happened. State the consequence next to the choice, not in a dialog after it.
3. **Is it one word for one thing**, the same in all three clients? Russian without calques and inner terms. Compare `web/src`, `crates/desktop/src/en.json` and `android/app/src/main/res/values/strings.xml`.
4. **Does it tell the truth?** The button shows the mode that is in force, the number is the real one, «Готово» only when nothing runs.
5. **All its states:** empty, loading, error with what to do next, no link to the host, long text, 100 items, 390 px, touch targets of 44 px.
6. **Reachable** by keyboard and from the palette, with a visible focus.

The agent never moves the person: no tab switches by itself, the feed follows only at the bottom, a draft is never lost.

Show the owner a change as PNG in the reply.
