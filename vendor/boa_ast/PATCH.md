# Correzione di Iris a `boa_ast`

Copia di `core/ast` di Boa (DioxusLabs/boa, rev `781f6b1329e340febcc1ef38e760e717b3f322cd`,
versione 0.22.0) con due modifiche, segnate nel codice dal commento "Iris patch".

## `this` nelle frecce annidate

In `src/scope_analyzer.rs` (`visit_function_like`).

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
un Boa che la contiene, questa modifica si può togliere.

## I nomi che vede un `eval`

In `src/operations/mod.rs` (`contains`), `src/scope_analyzer.rs`
(`visit_class_element_mut`), `src/scope.rs` (`copy_for_one_call`,
`seen_from_call`) e, in `boa_engine`, `builtins/eval/mod.rs` e
`environments/runtime/declarative/function.rs`.

**Il primo problema: `eval` in un metodo.** Boa tiene i nomi di una funzione nei
registri, che nessun altro vede. Li mette in un ambiente solo se qualcuno di
fuori li usa, o se dentro c'è un `eval`, che può usarli tutti. La ricerca di
`eval` però saltava i metodi, i campi delle classi e i blocchi `static`:

    function f(x) { return { m() { return eval("x") } } }
    f(7).m()   // Boa originale: panic; browser: 7

**La correzione.** La ricerca entra anche lì. Inoltre l'analisi visita il nome
calcolato dei metodi di classe (`[nome()]() {}`), che è codice anche lui: prima
le funzioni scritte lì dentro restavano senza analisi.

**Il secondo problema: le `var` create da `eval`.** Tutte le chiamate di una
funzione condividono la stessa descrizione dei nomi, e un `eval` vi aggiungeva
le sue `var`. Le altre chiamate trovavano un nome che non avevano: panic se la
chiamata era cominciata prima, `ReferenceError` se cominciava dopo.

    function f(s) { eval(s); return b }
    var b = 1; f("var b = 2"); f("")   // Boa originale: ReferenceError; browser: 1

**La correzione.** La chiamata che esegue un `eval` non rigido riceve una copia
della descrizione, e i nomi nuovi vanno lì. Il codice dell'`eval` vede la copia
al posto dell'originale. Chi non usa `eval` non paga niente.

Corregge gli ultimi quattro panic di test262 (`staging/sm`:
`regress-554955-1`, `-2`, `-3` e `fields-static-class-name-binding-eval`). Test
in `packages/blitz-vibey-script/tests/eval_scopes.rs`. Da proporre a Boa.
