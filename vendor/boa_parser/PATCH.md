# Correzione di Iris a `boa_parser`

Copia di `core/parser` di Boa (DioxusLabs/boa, rev `781f6b1329e340febcc1ef38e760e717b3f322cd`,
versione 0.22.0). Le modifiche hanno il commento "Iris patch".

## Un tetto a quanto è annidato il codice

In `src/parser/cursor/depth.rs` (nuovo), `src/error/mod.rs` (`Error::TooDeep`),
`src/parser/mod.rs` (`set_lowest_stack_address`) e nelle funzioni che ricorrono:
espressioni, istruzioni, dichiarazioni, destrutturazioni.

**Il problema.** Il parser chiama se stesso a ogni livello di codice annidato, e
così fanno l'analisi degli ambiti, il compilatore e la distruzione dell'albero.
Centomila `!`, `x=>`, `else if` o `1?1:` di fila finivano lo stack e chiudevano il
processo, anche da un `eval` dentro `try`. Un controllo sul testo che contava
le parentesi, com'era prima in Blitz, non li vedeva.

**La correzione.** Due limiti, perché i due costi sono diversi:

- **il parser** guarda quanto stack ha usato, come il resto del motore: un
  livello tra parentesi costa circa 30 KB, uno di `{` 3 KB. Chi crea il parser
  dice fin dove può arrivare (`set_lowest_stack_address`; il motore gli dà
  metà dello stack ancora libero);
- **l'albero** ha un'altezza massima, 20 000. La contano `Cursor::nested`, che
  vale 4 per ogni livello, e `Cursor::add_link`, che vale 1 per ogni operatore
  di una catena: `a.b.c` o `1+2+3` si leggono con un ciclo, ma ogni operatore
  alza l'albero. Il conto è per eccesso e costa due somme. Il compilatore usa
  al massimo 1 KB per unità, quindi 20 MB dei 32 che gli restano.

Oltre un limite l'errore è `Error::TooDeep`, che il motore trasforma nel
`RangeError: Maximum call stack size exceeded` di V8.

Misure dei costi: programma compilato per il rilascio, Windows, dicembre 2026.

## Le catene di `.nome` non si ripercorrono a ogni passo

In `expression/left_hand_side/member.rs` e `call.rs`. La posizione d'inizio della
catena serviva solo ai campi privati (`a.#b`), ma si cercava a ogni `.`,
ripercorrendo tutta la catena: `a.a.a…` costava il quadrato della lunghezza.

Test in `packages/blitz-vibey-script/tests/recursion.rs`. Le due correzioni sono
candidate da proporre a Boa.
