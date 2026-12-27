<img src="assets/ferrofiles.png" width="96" alt="FerroFiles-Logo">

# FerroFiles

[English](README.md)

Schneller Dateimanager für Windows, geschrieben in Rust (egui/wgpu).

## Systemvoraussetzungen

* Windows 10 / 11 (x64)
* Windows Server 2016, 2019, 2022, 2025 – auch ohne Grafikkarte (RDP, VMs)
* Läuft ohne Installation, kein Visual-C++-Redistributable nötig (statisch gelinkt)

## Download

Alles gibt es bei der [neuesten Version](https://github.com/chrxscode/ferrofiles/releases/latest):

* **`FerroFiles-Setup-<version>.exe`** installiert FerroFiles für das eigene Benutzerkonto, mit Eintrag im Startmenü und Deinstallation. Adminrechte sind nicht nötig
* **`FerroFiles.exe`** läuft ohne Installation
* **`FerroFiles-portable-<version>.zip`** speichert auch die Einstellungen neben der EXE

Die Dateien sind nicht signiert, deshalb fragt Windows beim ersten Start eventuell nach.

## Portable-Version

`FerroFiles-portable-<version>.zip` entpacken und `FerroFiles.exe` starten.
Liegt `portable.txt` neben der EXE, landen alle Einstellungen im Ordner `data`
daneben (z. B. auf einem USB-Stick). Ohne diese Datei nutzt das Programm
`%APPDATA%\FerroFiles`. Einstellungen der Vorgängerversionen „Ferrox“ und „CBS Explorer“ werden beim
ersten Start automatisch übernommen.

## Start-Optionen

| Option | Wirkung |
|---|---|
| `FerroFiles.exe D:\Daten` | Startet direkt in einem Ordner |
| `FerroFiles.exe D:\Quelle \\server\ziel --compare` | Zwei Ordner nebeneinander öffnen und sofort vergleichen |
| `--tab D:\Daten` | Öffnet den Ordner als Tab im laufenden FerroFiles |
| `--set-default` | FerroFiles als Standard-Dateimanager eintragen |
| `--remove-default` | Nicht mehr Standard-Dateimanager sein |
| `--software` | Erzwingt den CPU-Renderer (WARP), z. B. bei Grafikfehlern per RDP |
| `WGPU_BACKEND=vulkan` | Anderes Grafik-Backend wählen (Standard: DX12) |

## Warum schneller als der Windows Explorer?

* **Paralleles Kopieren:** Kleine Dateien kopieren 8 Threads gleichzeitig (einstellbar 1–32).
  Gerade bei Netzwerkfreigaben (SMB) und SSDs bringt das ein Vielfaches an Tempo.
* **Große Dateien ungepuffert:** Ab 64 MiB (einstellbar) mit `COPY_FILE_NO_BUFFERING`
  am Dateisystem-Cache vorbei. Der Durchsatz bleibt konstant, der RAM wird nicht geflutet.
* **Eine Rückfrage statt vieler:** Konflikte werden vorab gezählt und einmal entschieden
  (Ersetzen, nur ältere ersetzen, Überspringen, Beide behalten).
* **Verschieben auf demselben Laufwerk** ist ein reines Umbenennen.
* **Nichts blockiert die Oberfläche:** Ordner laden, Suchen und Kopieren laufen in Hintergrund-Threads.
* **ZIP parallel entpacken:** jeder Thread dekomprimiert eigene Einträge.

## Funktionen

* Tabs je Spalte, Zweispalten-Ansicht (Dual Pane)
* Breadcrumb-Adresszeile (Klick daneben = Pfad eintippen, `%USERPROFILE%` usw. wird aufgelöst)
* Sortierbare Detailansicht mit natürlicher Sortierung, Sofort-Filter, rekursive Suche (`*`/`?`)
* **⚡ Sofortsuche** (Strg+Umschalt+F): Treffer vom ganzen Laufwerk schon beim Tippen, von „Dieser PC“ aus auf allen Laufwerken.
* **Design „Glas“** (Einstellungen): dunkles, durchscheinendes Fenster mit Tabs in der Titelleiste. Der unscharfe Hintergrund braucht Windows 11 (ab 22H2).
  Mehrere Wörter grenzen ein, `*`/`?` gehen auch. Braucht Adminrechte und lokale NTFS-Laufwerke
* **Deutsch und Englisch:** FerroFiles richtet sich nach der Sprache von Windows. Umstellen geht in den Einstellungen
* ZIP-Archive wie Ordner öffnen, Dateien daraus öffnen, kopieren und entpacken
* Kopieren/Einfügen kompatibel mit dem Windows Explorer (Zwischenablage)
* **Ziehen & Ablegen** zwischen Spalten, auf Ordner, Tabs, Adresszeile und Seitenleiste sowie von und zu anderen Programmen.
  Gleiches Laufwerk verschiebt, anderes kopiert; Strg erzwingt Kopieren, Umschalt Verschieben, Esc bricht ab.
  Aus anderen Programmen wird kopiert (Umschalt verschiebt). ZIP-Inhalte lassen sich nur innerhalb von FerroFiles ziehen
* **Rückgängig** (Strg+Z, bis zu 50 Schritte je Sitzung): Umbenennen, Verschieben, Kopieren, Entpacken, Papierkorb, neuer Ordner.
  Überschreibt nie etwas; seitdem geänderte Kopien bleiben erhalten. Ersetzte und endgültig gelöschte Dateien kommen nicht zurück
* **Windows-Kontextmenü** (Umschalt+Rechtsklick oder „Windows-Menü …“): 7-Zip, Senden an, Virenscanner und andere Programme.
  Ausschneiden, Kopieren, Löschen und Einfügen daraus übernimmt FerroFiles, damit Strg+Z funktioniert
* **Dateivorschau** (🖼 Vorschau oder Alt+P): Texte, PDFs zum Blättern, Bilder und alles, wofür Windows eine Miniatur kennt.
  Lädt im Hintergrund; Dateien, die nur in der Cloud liegen, werden dafür nicht heruntergeladen
* **Mehrere umbenennen** (markieren, dann F2): Suchen und Ersetzen oder neue Namen mit Nummer und Datum, Groß-/Kleinschreibung.
  Zeigt die neuen Namen vorab, überschreibt nie etwas und lässt sich mit Strg+Z rückgängig machen
* Papierkorb oder endgültig löschen, Umbenennen, Neuer Ordner, Eigenschaften-Dialog, „Öffnen mit"
* Automatisches Aktualisieren bei Änderungen im Ordner
* Seitenleiste mit Schnellzugriff, angehefteten Ordnern und Laufwerken samt Füllstand
* Dark Mode, Light Mode oder Windows-Einstellung folgen
* **Ordnervergleich** (⚖ Vergleichen): beide Spalten farbig markiert, inkl. Unterordnern; Angleichen per Klick (ersetzt nur ältere Dateien)
* **Speicheranalyse** (📊 Speicher, oder Rechtsklick auf Ordner/Laufwerk): wie TreeSize – Ordnerbaum nach Größe,
  größte Dateien, Dateitypen; Auswahl (Strg+Klick) per Rechtsklick, Knopf oder Entf / Umschalt+Entf in den Papierkorb oder endgültig löschen.
  Verknüpfungspunkte (Junctions) werden nicht verfolgt. Für Systemordner ohne Zugriff als Administrator starten.
* **Löschvorschläge** (Reiter 💡 Vorschläge in der Speicheranalyse): temporäre Dateien, Caches, Papierkorb,
  Absturzberichte und alte Protokolle, Windows-Update-Reste (grün = sicher, vorausgewählt), dazu
  Build-Ordner eigener Projekte (`node_modules`, Rust-`target`, Unity-`Library` …), alte Installer in Downloads,
  große alte Dateien und **doppelte Dateien** (gleicher Inhalt per Prüfsumme, die älteste Kopie bleibt;
  Programm- und Spieleordner werden ausgelassen). Gelb = bitte prüfen, nie vorausgewählt.
  Gelöscht wird nur nach Rückfrage.

## Updates

FerroFiles sucht beim Start im Hintergrund nach einer neuen Version (GitHub-Releases von
[chrxscode/ferrofiles](https://github.com/chrxscode/ferrofiles/releases)); von Hand über **ℹ → Nach Updates suchen**.
Gibt es eine, zeigt FerroFiles die Neuerungen und fragt nach. Erst nach Bestätigung wird die neue `FerroFiles.exe`
geladen, auf Größe und SHA-256-Prüfsumme geprüft, gegen die laufende EXE getauscht und FerroFiles neu gestartet –
Einstellungen und Tabs bleiben erhalten. Liegt FerroFiles in einem Ordner ohne Schreibrechte (z. B. Programme),
das Update einmal mit „Als Administrator ausführen“ starten. Abschalten: ℹ oder ⚙ → „Beim Start suchen“.

## Standard-Dateimanager

Mit „Als Standard-Dateimanager verwenden“ in den Einstellungen öffnen sich Ordner und Laufwerke vom Desktop und aus anderen Programmen in FerroFiles.
Läuft es schon, öffnet sich der Ordner als neuer Tab. Das gilt nur für das eigene Benutzerkonto und braucht keine Adminrechte.

* „Öffnen“ im Kontextmenü von Windows bleibt beim Explorer, ebenso Programme, die `explorer.exe` selbst starten
* In neuen Versionen von Windows 11 öffnet Windows+E weiterhin den Explorer
* Vor dem Löschen von `FerroFiles.exe` ausschalten, sonst öffnen sich Ordner per Doppelklick nicht mehr.
  Beim Deinstallieren passiert das von selbst, `FerroFiles.exe --remove-default` macht dasselbe. Nach dem Verschieben der EXE sie einmal starten

## Administratorrechte

Startet FerroFiles ohne Adminrechte, fragt es, ob es sich als Administrator neu starten soll (UAC-Abfrage) –
sonst klappen z. B. Änderungen in Systemordnern oder das Bereinigen von Windows-Update-Resten nicht.
„Nicht mehr fragen“ schaltet die Frage ab; über ℹ lässt sie sich wieder einschalten oder FerroFiles jederzeit
als Administrator neu starten. Als Administrator funktioniert Ziehen & Ablegen aus dem normalen Explorer
nicht (Windows-Sicherheit).

## Tastenkürzel

| Taste | Aktion |
|---|---|
| Strg+T / Strg+W | Tab öffnen / schließen |
| Strg+Tab | Nächster Tab |
| Strg+L | Adresse eingeben |
| Strg+Umschalt+F | Sofortsuche ein/aus |
| Strg+F | Filter; Enter darin = Unterordner durchsuchen, Esc beendet |
| Strg+C / X / V | Kopieren / Ausschneiden / Einfügen |
| Strg+Z | Letzten Vorgang rückgängig machen |
| F5 / F6 | In andere Spalte kopieren / verschieben (Zweispaltig), sonst F5 = Aktualisieren |
| Tab | Spalte wechseln |
| F2 | Umbenennen, bei mehreren markierten Elementen alle auf einmal |
| F7, Strg+Umschalt+N | Neuer Ordner |
| Entf / Umschalt+Entf | Papierkorb / endgültig löschen |
| Alt+← / → / ↑, Rücktaste | Zurück / Vor / Übergeordneter Ordner |
| Alt+P | Dateivorschau ein / aus |
| Buchstaben tippen | Zum passenden Eintrag springen |

## Bauen

```powershell
cargo build --release              # target\release\FerroFiles.exe
.\build-portable.ps1                # dist\FerroFiles-portable-<version>.zip
.\build-installer.ps1               # dist\FerroFiles-Setup-<version>.exe (braucht Inno Setup 6.7)
cargo test --release                # Tests inkl. Kopier-Engine
python scripts\make_icon.py         # Icon neu erzeugen (assets\ferrofiles.ico/.png, braucht Pillow)
```

### Neue Version veröffentlichen

1. Version in `Cargo.toml` erhöhen und committen.
2. `.\release.ps1 -Notes "Was ist neu"` – baut, pusht, setzt das Tag `v<version>` und lädt
   `FerroFiles.exe` (für den Updater), Installer und Portable-ZIP als GitHub-Release hoch.
