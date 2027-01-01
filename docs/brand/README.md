# ruvi-harness brand guide

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="./svg/ruvi-harness-wordmark-dark.svg">
  <img alt="ruvi harness wordmark: the name in lowercase with the unfinished cursor on the h" src="./svg/ruvi-harness-wordmark-light.svg" height="119">
</picture>

Colors, font and don'ts are in the [ruvi brand guide](https://github.com/Rue0612/ruvi/blob/main/docs/brand/README.md). This page has only what is different here.

## The mark

| Light | Dark |
|---|---|
| <img alt="ruvi harness app icon, light" src="./svg/ruvi-harness-icon-light.svg" width="180"> | <img alt="ruvi harness app icon, dark" src="./svg/ruvi-harness-icon-dark.svg" width="180"> |

The ruvi mark, with the cursor still being built.

## The letters

<img alt="The letters in the ruvi harness mark: r, h" src="./guide/letters.svg" width="380">

- **r** is for ruvi.
- **h** is for harness: the cursor without its top-right corner is tall on the left and lower on the right.

## Why

- **Missing corner and dots:** the cursor is still being assembled, for agents at work.
- **No V:** the cursor isn't finished, so it isn't cut yet.
- **Curved dots:** they follow the icon's rounded corner.
- **Braille at small sizes:** the dots disappear at 16 px and both icons would look the same. `⣷` keeps the missing corner and still reads as an h.

## Construction

<img alt="Construction of the ruvi harness mark: the ruvi mark's frame, the cursor on a 4 by 9 grid, a 2 by 2 piece missing at the top right, dots inside the icon corner" src="./guide/construction.svg" width="620">

- The r and the cursor have the size and the place they have in the ruvi mark, at every icon size.
- The cursor is cut on a 4 × 9 grid, and a 2 × 2 piece is gone at the top right: half the width, like the missing dot of `⣷`.
- 13 square dots get smaller as they move away, from the missing piece to the icon's corner.
- In the wordmark and on the start screen, only 1 piece is gone.

## Icon sizes

| | 16 px | 24 px | 32 px | 48 px | 64 px | 128 px | 256 px |
|---|---|---|---|---|---|---|---|
| Light | <img alt="ruvi harness 16 px light" src="./png/ruvi-harness-16-light.png" width="16"> | <img alt="ruvi harness 24 px light" src="./png/ruvi-harness-24-light.png" width="24"> | <img alt="ruvi harness 32 px light" src="./png/ruvi-harness-32-light.png" width="32"> | <img alt="ruvi harness 48 px light" src="./png/ruvi-harness-48-light.png" width="48"> | <img alt="ruvi harness 64 px light" src="./png/ruvi-harness-64-light.png" width="64"> | <img alt="ruvi harness 128 px light" src="./png/ruvi-harness-128-light.png" width="128"> | <img alt="ruvi harness 256 px light" src="./png/ruvi-harness-256-light.png" width="256"> |
| Dark | <img alt="ruvi harness 16 px dark" src="./png/ruvi-harness-16-dark.png" width="16"> | <img alt="ruvi harness 24 px dark" src="./png/ruvi-harness-24-dark.png" width="24"> | <img alt="ruvi harness 32 px dark" src="./png/ruvi-harness-32-dark.png" width="32"> | <img alt="ruvi harness 48 px dark" src="./png/ruvi-harness-48-dark.png" width="48"> | <img alt="ruvi harness 64 px dark" src="./png/ruvi-harness-64-dark.png" width="64"> | <img alt="ruvi harness 128 px dark" src="./png/ruvi-harness-128-dark.png" width="128"> | <img alt="ruvi harness 256 px dark" src="./png/ruvi-harness-256-dark.png" width="256"> |

- **48 px and up:** vector with dots.
- **24 and 32 px:** vector with the braille cursor.
- **16 px:** drawn pixel by pixel, in braille with 2 × 2 px dots.

[`png/`](./png/) also has 512 and 1024 px.

## Animation

<img alt="ruvi is typed, the cursor becomes a braille spinner while harness forms from dots, then it blinks on the h" src="./guide/animation.gif" width="568">

- `ruvi` is typed, then the cursor becomes a braille spinner (`⣾⣽⣻⢿⡿⣟⣯⣷`, 70 ms per frame) while `arness` forms from dots.
- It then blinks on the h, rebuilding `⣀ ⣤ ⣶ ⣷` each time.
- The harness start screen adds the big mark over the name. Its cursor builds itself from the bottom up while `arness` forms, with the dots flying into it. Both cursors then blink twice at that same pace: 600 ms lit, 600 ms dark and 1.2 s to build again, with `⣀ ⣤ ⣶ ⣷` spread over it.
- Braille, because command-line spinners already use it and every terminal can show it.

## Files

Each has a `light` and a `dark` version, named after the background. They are the source of truth: edit both together.

| File in [`svg/`](./svg/) | What |
|---|---|
| `ruvi-harness-icon` | App icon with dots, 48 px and up |
| `ruvi-harness-icon-small` | App icon in braille, 24 and 32 px |
| `ruvi-harness-icon-16` | App icon, 16 px |
| `ruvi-harness-mark` | The mark with no tile |
| `ruvi-harness-wordmark` | The name |

[`guide/`](./guide/) holds the pictures of this page.
