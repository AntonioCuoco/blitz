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

## La riga e la colonna degli errori senza posizione

In `src/bytecompiler/mod.rs` (`binding_read_may_throw`, `access_get`,
`compile_decl`) e `src/bytecompiler/statement/mod.rs` (`statement_span`,
`variable_span`, `compile_stmt`).

**Il problema.** Boa salva nella mappa del codice la posizione solo dove pensa
che si possa lanciare un errore: chiamate, accessi alle proprietà,
assegnamenti, operatori unari, `throw` e l'inizio dei corpi delle funzioni. La
lettura di un nome manca, anche se lancia `ReferenceError` (nome non definito,
o `let`/`const` letto prima della dichiarazione), e mancano gli operatori
binari, `for…of` su un valore che non si scorre e la destrutturazione di
`null`. Così `let a = nome_non_definito;` al primo livello di uno script non
aveva nessuna riga (0:0), e dentro una funzione prendeva la riga del corpo.
Sul main di Boa (dicembre 2026) è ancora così: non è una scelta (la PR
upstream #4607 elenca proprio "X is not defined" tra gli errori che vuole
localizzare), è una dimenticanza; la parsimonia ha però un motivo, ogni voce
della mappa costa 12 byte.

**La correzione.**
- La lettura di un nome che può fallire segna la posizione del nome stesso:
  riga e colonna uguali a Chrome. Può fallire un nome non trovato o cercato a
  tempo di esecuzione (globale, dentro `with`) e un `let`/`const`/`class` in un
  ambiente; non può fallire un `var`, un parametro o una funzione in un
  ambiente, né una lettura da registro: queste non pagano niente.
- Ogni istruzione e dichiarazione segna, come riserva, l'inizio della sua
  espressione principale (o della prima variabile dichiarata), perché le
  istruzioni di Boa non hanno una posizione propria: gli errori senza
  posizione hanno almeno la riga giusta. Prima c'era solo per le istruzioni
  fatte di un'espressione.

**Il costo**, misurato sulle voci della mappa compilando tre script veri
minificati (axe 564 KB, terser 1 MB, primevue 1,9 MB): da 38 452 / 31 393 /
109 670 a 47 517 / 42 841 / 149 686 voci, cioè +24–36%, circa un quarto di byte
per byte di script. Nessuna istruzione macchina in più: la mappa si legge solo
quando c'è un errore. Senza la regola su `var` e parametri il costo era +46–73%.

Nessun `unsafe`. Test in `packages/blitz-vibey-script/tests/error_reporting.rs`
(`a_name_that_is_not_defined_is_found_where_chrome_finds_it`,
`an_error_with_no_position_of_its_own_has_the_line_of_its_statement`).
Candidata da proporre a Boa, insieme a `source_positions()`.

## Fermare lo script da un altro filo

In `src/vm/mod.rs` (`Vm::interrupt_signal`, `check_interrupt_signal`),
`src/context/mod.rs` (`Context::interrupt_signal`),
`src/vm/opcode/iteration/loop_ops.rs` e `src/error/mod.rs`
(`RuntimeLimitError::Interrupted`).

**Il problema.** Uno script che non finisce (`while (true) {}`) tiene il filo
del motore per sempre. Boa può solo contare i giri di ogni ciclo, e il numero
dice poco del tempo: 200 milioni di giri vuoti sono 3 secondi, con un corpo
pesante sono molti minuti (reddit.com, Iris B4). Chi ospita il motore non ha un
modo per dire "basta": sul main di Boa (dicembre 2026) non c'è (Iris B7,
passo 1).

**La correzione.** `Context::interrupt_signal()` dà un `Arc<AtomicBool>` che
qualsiasi filo può accendere. Boa lo legge dove conta i giri dei cicli e dove
controlla la profondità delle chiamate, e se è acceso lancia un errore che il
JavaScript non può prendere, come gli altri limiti. Il segnale resta acceso
finché chi ospita non lo spegne: così si fermano anche gli script sotto una
funzione nativa che ha ingoiato l'errore. Un'operazione nativa lunga che non
chiama JavaScript (una regex catastrofica) non si ferma.

**Il costo.** Una lettura atomica rilassata per giro di ciclo e per chiamata.
Misurato prima e dopo, alternati: circa 3% su un ciclo vuoto, niente di
visibile su un ciclo con un corpo, sulle chiamate di funzioni JavaScript e
sugli array, 7-8% sulle chiamate di una funzione nativa quasi vuota
(`Math.abs`). Il controllo nelle funzioni native serve: un iteratore fatto
solo di funzioni native non passa né da un ciclo né da una funzione JavaScript.

Nessun `unsafe`. Test in `packages/blitz-vibey-script/tests/interruption.rs`.
Candidata da proporre a Boa.

## La lunghezza massima delle stringhe

In `src/string_limit.rs` (nuovo) e in ogni funzione che costruisce una stringa
più lunga dei suoi pezzi: `value/operations.rs`, `vm/opcode/concat/mod.rs`,
`native_function/mod.rs` e, in `builtins/`, `array`, `bigint`, `error`,
`escape`, `function`, `json`, `object`, `regexp`, `string`, `typed_array`, `uri`.

**Il problema.** Il limite era `u32::MAX` caratteri, e lo controllavano solo
`repeat`, `padStart` e `padEnd`. Le altre vie (`+`, template, `concat`, `join`,
`replace`, `JSON.stringify`...) chiedevano la memoria e basta. I costruttori di
`boa_string` non possono dare un errore: se la memoria manca, il processo si
chiude. `s += s` in un ciclo bastava, e `staging/sm/String/replace-math.js` di
test262 chiedeva 32 GB. In più `join` riservava il posto per la `length`
dichiarata dall'oggetto: `[].join.call({ length: 2 ** 53 - 1 })` era un panic.
`repeat` e `join` tenevano prima una lista con una voce per ogni pezzo: 6 GB
per `'x'.repeat(2 ** 28)`.

**La correzione.** Il limite è quello di V8 a 64 bit, 2^29 - 24, con lo stesso
errore (`RangeError: Invalid string length`), dato **prima** di allocare:

- `concat_strings` per chi conosce già tutti i pezzi;
- `StringAccumulator` per chi li trova strada facendo: tiene un byte per
  carattere finché può, quindi molti risultati occupano la metà;
- `check_case_mapped_length` e `check_normalized_length` misurano prima il
  risultato di `toUpperCase` e `normalize`, solo per le stringhe enormi;
- il valore di ogni funzione nativa si controlla quando torna al JavaScript
  (`native_function/mod.rs`): vale anche per le funzioni di chi ospita Boa.

`JSON.stringify` unisce gli elementi man mano, invece di tenerli tutti e unirli
alla fine. `GetSubstitution` restituisce subito un testo senza `$`.

Nessun `unsafe`. Test in `src/string_limit.rs` e in
`packages/blitz-vibey-script/tests/string_limit.rs`. Candidata da proporre a
Boa, dove il limite serve a tutti.

## Le ricorsioni si fermano prima che finisca lo stack

In `src/native_stack.rs` (nuovo), `vm/mod.rs` (`check_native_stack`,
`check_runtime_limits`), `object/internal_methods/mod.rs`,
`object/operations.rs` e, in `builtins/`, `array`, `function`, `json`, `proxy`.

**Il problema.** Il tetto di Boa conta le chiamate che rientrano nella macchina
virtuale. Quello che ricorre solo in Rust gli sfugge: un `Proxy` di un `Proxy`,
`flat`, `JSON.stringify` di valori annidati, gli iteratori concatenati, la
ricerca lungo i prototipi. Lo stack finiva e il processo si chiudeva. Inoltre il
tetto dava un errore che JavaScript non può prendere, mentre nei browser è un
`RangeError` normale.

**La correzione.** Come V8, si guarda quanto stack è rimasto:

- a uno script va al massimo metà dello stack libero quando nasce il `Context`.
  L'altra metà serve a chi gira tra un controllo e l'altro: il parser,
  un'impaginazione chiesta dallo script, la costruzione dell'errore;
- il controllo sta all'inizio di ogni chiamata, e nelle funzioni che ricorrono
  senza chiamarne;
- l'errore è `RangeError: Maximum call stack size exceeded`, anche per il numero
  di chiamate e per lo stack dei valori. Si può prendere con `catch`. Uno script
  che così non finisce mai si ferma con il segnale di interruzione;
- `IsArray` e `GetFunctionRealm` sono diventati cicli;
- il nome di una funzione legata più volte (`bind`) smette di crescere dopo 8192
  caratteri: con un "bound" in più a ogni passaggio, un milione di `bind`
  chiedeva terabyte. V8 scrive il nome solo quando qualcuno lo legge;
- il parser riceve metà dello stack ancora libero (`parser_of`), e il suo
  errore per il codice troppo annidato diventa lo stesso `RangeError` (vedi
  `vendor/boa_parser/PATCH.md`);
- `JSON.parse` controlla il testo senza costruirne il valore: la libreria si
  fermava a 128 livelli, e rifiutava i numeri come `1e999`.

Un `unsafe`: `GetCurrentThreadStackLimits` di Windows, che dice dove finisce lo
stack. Sugli altri sistemi si assumono 2 MB, lo stack dei thread di Rust. Tre
test di Boa si aspettavano l'errore che non si prende: ora si aspettano il
`RangeError`. Test in `src/native_stack.rs` e in
`packages/blitz-vibey-script/tests/recursion.rs`.

## I rifiuti si raccolgono in base alla memoria vera

In `src/heap_pressure.rs` (nuovo), `object/jsobject.rs` (dove nasce ogni
oggetto) e, in `builtins/`, `array` e `array_buffer`.

**Il problema.** `boa_gc` decide quando raccogliere contando solo la misura dei
suoi oggetti. Quello che tengono fuori (gli elementi di un array, i byte di un
`ArrayBuffer`, le stringhe lunghe, le tabelle delle `Map`) non lo vede. Uno
script che usa e butta via array da 8 MB accumulava gigabyte di rifiuti dietro
pochi byte di oggetti, finché il sistema rifiutava la memoria e il processo si
chiudeva. Prima non si notava perché `fill` era così lento da non arrivarci.

**La correzione:**

- chi usa Boa può dire quanta memoria usa il processo
  (`set_memory_in_use_source`): in Iris la conta l'allocatore. Senza questa
  funzione Boa si comporta come prima;
- quando nasce un oggetto, se la memoria è cresciuta di 64 MB, o della metà di
  quella rimasta dopo l'ultima raccolta se è di più, si raccoglie. La crescita
  in proporzione tiene il costo di tutte le raccolte in linea con la memoria
  finale;
- se la memoria scende di molto da sola, la prossima raccolta si avvicina;
- un `ArrayBuffer` o un array grande che non trova posto fa raccogliere i
  rifiuti e riprova una volta, prima del `RangeError`.

Il controllo sta dove `Gc::new` può già raccogliere da sé: non aggiunge punti in
cui un riferimento può sparire. Test in `src/heap_pressure.rs`, in
`packages/blitz-vibey-script/tests/heap_pressure.rs` e, con la memoria vera, in
Iris.

## `fill` scrive tutti gli elementi insieme

In `src/object/property_map.rs` (`fill_dense`), `builtins/array/mod.rs`
(`fill_at_once`) e `builtins/typed_array/`.

**Il problema.** `Array.prototype.fill` chiamava `[[Set]]` per ogni elemento
(280 ns l'uno), e quello dei typed array convertiva il valore ogni volta (85
ns). Riempire un milione di elementi costava un quarto di secondo.

**La correzione.** Se nessuno può accorgersene (è un array, senza buchi prima
della fine, e i suoi prototipi non hanno elementi), gli elementi si scrivono in
un colpo solo: circa 1 ms per milione. In ogni altro caso resta la strada di
prima. Un typed array scrive il primo elemento e poi ne copia i byte, tranne
quando la memoria è condivisa con altri fili.

Scritti insieme, gli elementi chiedono anche la memoria in un colpo solo: oltre
2^27 (il massimo di V8 per elementi in fila), o se la memoria non basta, lo
script riceve `RangeError: Invalid array length` invece di chiudere il processo.
Test in `packages/blitz-vibey-script/tests/array_fill.rs`.
