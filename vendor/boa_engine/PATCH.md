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
