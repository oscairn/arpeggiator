// SPDX-License-Identifier: MIT
// Measured transposition of style-track notes: for a source note written on a C major 7 chord, the semitones it moves,
// beyond the shift of the root, when the held chord is of a given type.
#pragma once

namespace arp {

// The change for `degree` (0..11 semitones above the source root) of a note under rule `kind` (0 root transposition, 1 root fixed
// with a note by itself) and transposition table `table` (0..10) over a held chord of type `chordType` (0..34, doc/phrase-format.md),
// if that cell was measured.
bool styleChange(int kind, int table, int chordType, int degree, int& change);

}  // namespace arp
