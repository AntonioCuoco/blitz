# Correzione di Iris a `boa_engine`

Copia di `core/engine` di Boa (DioxusLabs/boa, rev `781f6b1329e340febcc1ef38e760e717b3f322cd`,
versione 0.22.0), presa con `cargo package` (il `Cargo.toml` ha già risolto le
dipendenze del workspace di Boa; quelle di Boa stesso puntano alla stessa rev
su git). Le modifiche sono segnate con "Iris patch".

## `Array.prototype.sort` con un confronto incoerente

In `src/builtins/array/mod.rs` (`sort_indexed_properties`, usata da `sort` e
`toSorted` degli array e dei typed array).

**Il problema.** Boa ordinava con `slice::sort_by` di Rust. Dalla versione 1.81
di Rust, `sort_by` va in panic se la funzione di confronto non è un ordine
totale. Una pagina può passare qualsiasi funzione (`() => Math.random() - 0.5`
per mescolare è comune): il motore si fermava. Succedeva su vk.com, vk.ru e
userapi.com nel giro dei 1000 siti (A5 della roadmap di Iris). La specifica
dice che con un confronto incoerente l'ordine è "definito dall'implementazione",
mai un errore.

**La correzione.** Un merge sort stabile scritto lì (`merge_sort`), che accetta
qualsiasi risposta e si ferma al primo errore lanciato dal confronto.

Anche la versione principale di Boa (boa-dev/boa) usa `sort_by`: la correzione
andrebbe proposta anche a loro. Quando Blitz passerà a un Boa che la contiene,
questa cartella e la sua riga di `[patch]` si possono togliere.

## Date nei formati che leggono i browser

In `src/builtins/date/legacy_parse.rs`, chiamato da `parse_date` in
`src/builtins/date/utils.rs` quando i tre formati di Boa non vanno.

**Il problema.** Boa leggeva solo il formato della specifica
(`2026-03-01T10:00:00Z`) e quelli di `toString` e `toUTCString`. Per lui erano
date non valide anche `"3/01/2026"`, `"March 1, 2026"` e
`"2026-03-01 10:00:00"`, che tutti i browser leggono. Su foxnews.com un ciclo
partiva da `new Date("3/01/" + anno + " 00:00:00")` e, con la data non valida,
non finiva più: la pagina restava bloccata (secondo giro dei 1000 siti, A5).

**La correzione.** Le regole del parser "legacy" di V8
(`src/date/dateparser-inl.h`): mese/giorno/anno con `/`, nomi dei mesi, ore a
12 con `am`/`pm`, fusi `UTC`/`GMT`/`EST`… e scostamenti `+0100`, testo tra
parentesi ignorato. Senza fuso, l'ora è locale come nei browser. Test in
`packages/blitz-vibey-script/tests/dates.rs`.

## Un tetto alla stampa dei valori

In `src/value/display/mod.rs` (`DISPLAY_LIMIT`, `limited`) e
`src/value/display/object.rs` (`display_obj`).

**Il problema.** `value.display()` scrive ogni oggetto che raggiunge, di nuovo
per ogni strada che ci arriva (taglia solo i cicli). Su un grafo con figli
condivisi il testo cresce in modo esponenziale. Su dropbox.com un errore non
gestito con un oggetto dentro è diventato una stringa da 38 GiB, e il processo
si è fermato.

**La correzione.** La stampa si ferma a 64 KiB e finisce con `…`. Lo scrittore
dà errore appena supera il tetto, quindi si ferma anche la visita del grafo.
Test in `packages/blitz-vibey-script/tests/runtime_limits.rs`.

## Riferimenti deboli agli oggetti

In `src/object/jsobject.rs` (`WeakJsObject`, `JsObject::downgrade`).

**Il problema.** Chi incorpora Boa non poteva tenere un oggetto senza tenerlo
vivo: `JsObject::inner()` è `pub(crate)`, e il `WeakRef` di JavaScript tiene
vivo l'oggetto fino alla fine del compito in corso. Il livello degli script di
Blitz tiene in una tabella l'oggetto di ogni nodo del DOM, e quella tabella lo
teneva vivo per sempre (Iris B3, "Memoria dei nodi.md").

**La correzione.** `JsObject::downgrade()` dà un `WeakJsObject`, costruito su
`WeakGc` come il `WeakRef` di Boa; `upgrade()` ridà l'oggetto se non è stato
raccolto, `is_alive()` lo dice. Nessun `unsafe`. Test in
`packages/blitz-vibey-script/tests/weak_objects.rs`. Da proporre a Boa.

## Dove nasce un errore, e lo stato delle promise rifiutate

In `src/error/mod.rs` (`JsError::source_positions`, `JsErrorSourcePosition`) e
`src/builtins/promise/mod.rs` (`Promise::rejection_reason`, `Promise::is_handled`).

**Il problema.** Lo standard HTML ("report an exception") dà a
`window.onerror` e all'`ErrorEvent` il file, la riga e la colonna dell'errore,
e i siti li usano per segnalare i propri errori (Sentry e simili). Boa le
conosce (le salva nello stack di ogni errore), ma solo per uso interno.
Allo stesso modo, prima di lanciare `unhandledrejection` lo standard legge se
la promise ha ricevuto un gestore (`[[PromiseIsHandled]]`) e il suo motivo,
che in Boa non erano leggibili da fuori (Iris B4, passo 6).

**La correzione.** `source_positions()` dà le posizioni dei frame, dal più interno,
di script e moduli con un percorso: per un oggetto `Error` dove è stato
creato, come fanno i browser, per ogni altro valore dove è stato lanciato.
`rejection_reason()` e `is_handled()` leggono i due campi della promise.

Boa segnava la posizione solo di chiamate, accessi alle proprietà,
assegnamenti e `throw`: un nome non definito (`undefined_variable;`) al primo
livello di uno script non aveva posizione, e dentro una funzione prendeva
l'inizio del corpo. In `src/bytecompiler/statement/mod.rs` ogni istruzione
fatta di un'espressione segna la sua posizione (una voce in più nella mappa
del codice per istruzione, nessuna istruzione macchina in più). Nessun
`unsafe`. Test in
`packages/blitz-vibey-script/tests/error_reporting.rs`.
