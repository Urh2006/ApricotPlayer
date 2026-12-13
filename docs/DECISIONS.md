# Trajne projektne odločitve

## D-001: Dostopnost je osnovna zahteva

Vse uporabniške funkcije morajo delovati s tipkovnico in NVDA. Focus order, dostopna imena, kontekstni meniji, Escape vedenje in screen-reader obvestila so del funkcionalnosti, ne naknadna izboljšava.

## D-002: Beta razvoj ostane ločen od stable veje

Predizdaje se pripravljajo na `beta` in objavljajo kot prerelease, stabilne izdaje pa na `main`. Updater na stable kanalu ne sme ponujati beta izdaje.

## D-003: Release ima dve nespremenljivi imeni artefaktov

Vsak release vsebuje:

- `ApricotPlayerSetup.exe`
- `ApricotPlayer.zip`

Updater in uporabniška dokumentacija se zanašata na ti imeni.

## D-004: Uporabniški podatki imajo prednost pred udobjem implementacije

Nastavitve, zgodovina, favorites, playlisti, queue, bookmarks, subscriptions, RSS podatki, pozicije in zadnja seja se zapisujejo varno in se pri namestitvi ali posodobitvi ne smejo izgubiti. Updater mora preveriti paket in omogočiti rollback celotnega runtimea.

## D-005: Običajna predvajalna pot mora ostati hitra

Fallbacki za cookies, alternativne YouTube cliente, HLS ali poškodovane streame se sprožijo šele po dokazani napaki. Običajen uspešen video ne sme zaradi njih dobiti dodatnega extraction klica ali zamika.

## D-006: Trenutni repo ima prednost pred starimi chati

Stari chati so pomembni za namen in razloge, vendar vsebujejo tudi že odpravljene buge, stare poti, prejšnjo monolitno arhitekturo in zaključene načrte. Ob konfliktu veljajo trenutna koda, testi, Git zgodovina, changelog in release notes.

## D-007: AudioVault spada v 1.0

AudioVault je potrjen pomemben feature ApricotPlayerja 1.0. Integracija je bila razvita in stabilizirana skozi beta izdaje ter ostaja del stabilnega izdelka.

## D-008: macOS mora imeti popolno funkcijsko pariteto

macOS izdaja ni okrnjena različica ApricotPlayerja. Imeti mora vse funkcije,
nastavitve, shortcute, kontekstne menije, podatkovne operacije in dostopne
tipkovnične poti, ki obstajajo na Windows. Windows uporablja Control, macOS pa
Command kot primarni modifier. Razlike so dovoljene samo za native sistemske
površine, kjer mora macOS implementacija ohraniti isto uporabniško dejanje.

Port ostane v enem skupnem codebaseu s platformnimi adapterji. Po prvi macOS
izdaji mora biti vsak nov feature implementiran in preverjen na obeh platformah
v istem razvojnem ciklu. Celoten obseg in acceptance manifest sta v
`docs/MACOS_PORT_PLAN.md`.

## D-009: macOS javni paket je DMG

Windows release ohrani nespremenljivi imeni `ApricotPlayerSetup.exe` in
`ApricotPlayer.zip`. Ko je macOS release pipeline aktiviran, isti release doda
`ApricotPlayer-macOS-arm64.dmg`. Ločen macOS ZIP ni del zahtevanega javnega
releasea.

Dokler ni Apple Developer računa, je lahko DMG ad-hoc podpisan in nenotariziran.
Release mora to jasno povedati in opisati pričakovano Gatekeeper opozorilo ter
uradno pot za enkratno odobritev v macOS System Settings. Lastna kriptografska
preverjanja updaterja ostanejo obvezna. Developer ID podpis in notarizacija sta
poznejša izboljšava ter ne blokirata prve zasebne ali zgodnje javne macOS izdaje.

## D-010: ApricotPlayer 2.0 je popoln Rust rewrite

ApricotPlayerjeva lastna aplikacijska koda bo za 2.0 prepisana v Rust brez
namerno izpuščenih funkcij. mpv, yt-dlp, FFmpeg, Node in Rubber Band ostanejo
izolirani third-party enginei; njihovo ponovno pisanje ni del produkta.

Windows Rust izdaja mora najprej doseči popolno funkcijsko, podatkovno,
tipkovnično in NVDA pariteto s trenutno Python izdajo. macOS implementacija se
začne šele po tem gateu in uporablja isti Rust core s platformnim AppKit
adapterjem. Spotify ni del osnovnega rewrita in se obravnava pozneje.

Avtoritativna izvedbena dokumenta sta `docs/RUST_REWRITE_PLAN.md` in
`docs/RUST_PARITY_MANIFEST.md`.

## D-011: Rust 2.0 alphe in bete ostanejo lokalne

Razvoj poteka na lokalni `rust-2.0` veji z lokalnimi commiti in tagi. Razvojnih
2.0 buildov se brez izrecne uporabnikove odobritve ne pusha, taga ali objavlja na
GitHubu. Namestijo se vzporedno kot `ApricotPlayer 2 Beta`, uporabljajo ločen
app-data direktorij in ne zamenjajo stabilne Python namestitve.

Prvi javni Rust build je odobreni 2.0 release. To je ozka izjema od D-002 za čas
rewrita; obstoječe 1.x beta/stable vedenje in končni 2.0 release se vedno ravnajo
po pravilih kanalov.

## D-012: Sinhronizacija naprav najprej samo prek Google Drive

Sinhronizacija in varnostne kopije uporabniških podatkov (nastavitve, favorites, zgodovina, playlisti, pozicije, bookmarks, subscriptions, RSS, queue, obvestila) tečejo prek uradne ApricotPlayer registracije za Google Drive z omejenima dovoljenjema `drive.appdata` in `drive.file`. Drugi ponudniki počakajo.

- Sinhronizirano stanje je skrita datoteka v appDataFolder, varnostne kopije so v vidni mapi "ApricotPlayer Backups". Medijske datoteke se ne nalagajo; mape se preslikajo z aliasi, manjkajoče datoteke so označene kot nedosegljive.
- Šifriranje (Argon2id + XChaCha20-Poly1305) je privzeto vklopljeno, z geslom v Credential Managerju oziroma Keychainu in obnovitvenim ključem. Nova naprava se odobri z obstoječe naprave ali z obnovitvenim ključem.
- Privzeti način je v ozadju, privzeta strategija pametno združevanje; izbrisi se prenesejo, pri pozicijah zmaga zadnje poslušanje, nerazrešeni spori gredo v center za obvestila brez kraje fokusa.
- Ob prvi sinhronizaciji uporabnik izbere združevanje (privzeto), lokalno ali oblak; prepis zahteva dodatno potrditev in pred njim se naredi varnostna kopija.
- Hramba kopij: 7 dnevnih, 4 tedenske, 3 mesečne; ročne kopije ostanejo.
- OAuth odjemalca se vgradita ob gradnji iz `APRICOT_GOOGLE_CLIENT_ID`/`APRICOT_GOOGLE_CLIENT_SECRET`; skrivnost se nikoli ne commita.
