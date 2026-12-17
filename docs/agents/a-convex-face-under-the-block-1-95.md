# A convex face under the block (1.95)

Moved word for word from `AGENTS.md` on 2026-12-15 so `AGENTS.md` stays short enough for every agent to load whole. These rules still apply. The short working rules are in [`AGENTS.md`](../../AGENTS.md); every moved section is listed in [the index](README.md).

## A convex face under the block (1.95)

The owner, on the reference kits: "when cut the keyed peg/plug side should be convex extrusion and the hole side should have a concave match cutout". 1.94 turned Extrude off under a block key (`sink: 0`), so the block stood on a face that only followed the seam. Now `pickReq` leaves `sink` and `sinkTaper` as set when Block is chosen and the boxes stay live: the piece split off ends in the extruded plug (level, leveled or even, its sides leaning in by Taper) with the block on its end, and the other piece has the matching hollow with the block's socket in its floor. Where the edge plug doesn't fit, the block stands on the plain face as in 1.94. Checked by rendering a limb cut this way on a reference figure (a tapered boss with a square block on it, sealed, unforced); not re-run through the page's own buttons.
