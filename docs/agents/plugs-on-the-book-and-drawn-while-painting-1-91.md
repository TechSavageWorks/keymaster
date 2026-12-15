# Plugs on the book, and drawn while painting (1.91)

Moved word for word from `AGENTS.md` on 2026-12-15 so `AGENTS.md` stays short enough for every agent to load whole. These rules still apply. The short working rules are in [`AGENTS.md`](../../AGENTS.md); every moved section is listed in [the index](README.md).

## Plugs on the book, and drawn while painting (1.91)

The owner, after 1.90, brushing the arm with the book at Extrude 5, Taper 20, Extra key None: "there is no plug showing. also no plug or extrusion on the book at all. i'm tired of this."
- **Drawn while painting**: `previewPainted` had returned before planning anything when the key type was None; it now plans (and draws the extrusion) whenever Extrude is on.
- **The book's lines get plugs**: their outline, a jagged CAD edge, couldn't be offset into a clean ring (`insetRing` gave up), and that ring was only needed to say where to measure room; `nudgeIn` moves each point in along the eased line instead, with no ring check.
- **A few thin points don't spoil the flat end**: the plane is fitted to the points with room for at least the shallowest depth wanted, when they are nine in ten of the line (the robe behind the book's edge is too thin at 7 of 316), and at the others the floor dips to stay inside the solid. The book's back now ends in one level face 12 mm into the robe.
- Known: two short book lines (where the book's underside and side meet the skirt) have solid behind almost none of their points, so they get no plug; and on the book's jagged outline the taper folds the floor ring at every angle, so its plug has straight sides.
