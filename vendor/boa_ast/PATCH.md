# Correzione di Iris a `boa_ast`

Copia di `core/ast` di Boa (DioxusLabs/boa, rev `781f6b1329e340febcc1ef38e760e717b3f322cd`,
versione 0.22.0) con una sola modifica, in `src/scope_analyzer.rs`
(`visit_function_like`, commento "Iris patch").

**Il problema.** Una funzione freccia non ha un suo `this`: usa quello della
funzione che la contiene. Boa, per risparmiare, crea il `this` di una funzione
solo se qualche freccia al suo interno lo usa, e lo segna guardando un solo
livello sopra la freccia. Con due frecce una dentro l'altra il segno finisce
sulla freccia esterna, che non ha un `this`, e la funzione vera non lo crea:
`this` vale `undefined`.

    function f() { return [1].map(x => (() => this)())[0] }
    f.call({ k: 1 })   // Boa originale: undefined; browser: { k: 1 }

È codice comune nei siti (Corriere: `this.pushTracking` dentro un listener
dentro un `forEach`, in un metodo di classe).

**La correzione.** Quando una freccia finisce di essere analizzata e risulta
segnata, il segno passa alla funzione che la contiene. Si ripete freccia per
freccia fino a una funzione normale.

Anche la versione principale di Boa (boa-dev/boa, dicembre 2026) ha lo stesso
codice: la correzione andrebbe proposta anche a loro. Quando Blitz passerà a
un Boa che la contiene, questa cartella e il `[patch]` si possono togliere.
