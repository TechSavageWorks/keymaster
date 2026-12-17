# Block keys, and a held pick taken off in parts (1.94)

Moved word for word from `AGENTS.md` on 2026-12-15 so `AGENTS.md` stays short enough for every agent to load whole. These rules still apply. The short working rules are in [`AGENTS.md`](../../AGENTS.md); every moved section is listed in [the index](README.md).

## Block keys, and a held pick taken off in parts (1.94)

The owner showed cast kits (limbs parted at clothing seams, each with one rectangular block in a matching socket, set well inside a smooth mating face) and said "make it so".
- **Block** (`cfg.block`, on by default and for settings saved before it; **Extra key: Block** in the regions panel, which rides beside `cfg.type` so the flat cut's key type is untouched): `pickReq` sends the plain cut face (`sink: 0`) with `cfg` as a square peg, one per line (`perArea: 1`), sized to fit from 6% of the part's diagonal (at most 40 mm, `sizeMax`) down, `lenRatio: 1.6` (`sizeLadder` reads it: a block is longer for its width), taper 12, aligned to the face. A square can't turn in its socket. Extrude and Taper were greyed while Block was chosen (until 1.95). `pickJointText` says "a block key … set in the middle of the cut face".
- **Split it into its parts instead** (`splitPickInParts`, `pickParts`, the button under a "held in N places" refusal, `KeymasterDebug.splitInParts`): the Parts regions the pick covers by half or more come off one at a time, smallest first, each picked as a click on it would be on whichever piece holds it by then, and cut only if it passes every check unforced; the round starts again after each cut, since taking one part off (a hand lying on a book) frees the next (the arm that closed the ring). Each cut is its own undo step.
- Checked on the page with the real renderer: the owner's arm with the book, Block: the pick is refused as held in 3 places, the button takes the parts off separately with no forcing.
- Not done yet, from the same references: round magnet or pin holes beside the block on the face, and a mating face recessed inside the clothing's rim like a cup.
