# 0150. Only a sure link is drawn in a review

Accepted, 2027-01-01. Extends [0108](./0108-a-common-name-proves-no-link.md) and [0149](./0149-the-types-written-say-whose-method-a-call-is.md).

**Decision:** a line on the review's map is a fact. What the code map only guesses by name is said in words, in the boxes:

- The box of what may need the other names up to 3 of them: "May use Disk::save or Tape::save: only the name says so."
- Counts of users say how many are a guess: "Used by 2 symbols, 1 not for sure."
- A box hangs from a sure link, or from its group when it has none.

**Why:** inside a group, Ruvi places each box after the first one that it needs, with a plain line. When that link was a guess, the map showed as a fact something that may be wrong. It is wrong most of the time: about 10% of the unsure links are real calls.

**Security:** nothing is looser. An unsure user still counts for what makes a change a risk, so no risk goes away. A link that is left out of the map still has its words.

**Rejected:**
- Another style for the line: Ruvi draws the lines of this map in one color, without labels, so it would change nothing on screen. A new look for them is Ruvi's, and a fainter line still places a box in the wrong place.
- Leaving unsure links out without a word: the reviewer would not know that something may be affected.

**Reopen if** Ruvi's map draws links between boxes with a style of their own.
