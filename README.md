# pc-tools

Kleine Windows-Programme für den PC (Rust, [egui](https://github.com/emilk/egui)). Jedes Programm ist eine einzelne portable `.exe` ohne Installation.

| Programm | Ordner | Zweck |
| --- | --- | --- |
| **Speicher-Analyse** | [`speicher-analyse/`](speicher-analyse/) | Zeigt als Treemap und Liste, welche Ordner und Dateien auf einem Laufwerk viel Platz belegen. Liste der größten Dateien, Duplikat-Suche (Größe → Teil-Hash → BLAKE3, Hardlinks werden erkannt), Löschen nur in den Papierkorb, mindestens ein Exemplar pro Duplikat-Gruppe bleibt immer erhalten. |
| **Batch-Umbenenner** | [`batch-umbenenner/`](batch-umbenenner/) | Viele Dateien auf einmal umbenennen, mit Live-Vorschau: Suchen & Ersetzen (auch regulärer Ausdruck), Nummerierung, Datum (EXIF-Aufnahmedatum oder Änderungsdatum), Schreibweise, Dateiendung. Probleme (Doppelte, ungültige Namen) werden vor dem Ausführen rot markiert; Umbenennen läuft zweiphasig und lässt sich rückgängig machen. |
| **Laufwerks-Info** | [`laufwerks-info/`](laufwerks-info/) | Zeigt für alle Laufwerke SMART-Werte (NVMe-Gesundheitsprotokoll und ATA-Attribute) mit Bewertung Gut/Vorsicht/Schlecht, Lebensdauer, Temperatur samt Verlauf und Grenzwerten, Betriebsstunden, geschriebene/gelesene Daten, Partitionen, Volumes und Gerätedaten (Firmware, Seriennummer, TRIM, Sektorgröße, Energiezustände). Eingebauter Tempotest (sequenziell und 4K zufällig, ohne Windows-Cache). „Bericht kopieren“ legt alles als Text in die Zwischenablage. SMART braucht Administratorrechte (Knopf „Als Administrator neu starten“). |

## Herunterladen

Fertige Programme gibt es unter [Releases](../../releases). Jedes Programm hat eigene Versionen, Tags heißen `speicher-analyse-v1.2.3`, `batch-umbenenner-v1.2.3` bzw. `laufwerks-info-v1.2.3`. Zu jedem Release gehört eine `SHA256SUMS`.

Die Programme sind nicht signiert: SmartScreen warnt beim ersten Start („Weitere Informationen“, dann „Trotzdem ausführen“). Sie nutzen die Windows-Schrift Segoe UI und laufen unter Windows 10 und 11 (x64).

## Bauen

Die CI (`.gitea/workflows/bauen.yml`) baut bei jedem Push auf `main` alle Programme per Cross-Compile (`x86_64-pc-windows-gnu`, MinGW) unter Linux. Lokal unter Linux:

```bash
rustup target add x86_64-pc-windows-gnu
sudo apt install gcc-mingw-w64-x86-64      # Debian/Ubuntu
bash scripts/bauen.sh                      # oder: bash scripts/bauen.sh batch-umbenenner
# Ergebnis: dist/Speicher-Analyse.exe, dist/Batch-Umbenenner.exe, dist/Laufwerks-Info.exe, dist/SHA256SUMS
```

Unter Windows geht auch direkt `cargo build --release` im jeweiligen Ordner (MSVC-Toolchain). Die Tests (`cargo test`) brauchen Windows, weil die Programme Windows-APIs nutzen; die CI baut sie nur mit.

## Neue Version veröffentlichen

1. `version` in `<programm>/Cargo.toml` erhöhen (und `Cargo.lock` mit `cargo build` aktualisieren), committen.
2. Release mit Tag `<programm>-v<version>` anlegen (Gitea-Oberfläche oder API). Die CI prüft, dass Tag und `Cargo.toml` übereinstimmen, baut das Programm und hängt `.exe` und `SHA256SUMS` an das Release.

## Sonstiges

- `speicher-analyse/python-prototyp/`: erste Fassung der Speicher-Analyse in Python/tkinter (abgelöst durch die Rust-Fassung, nur zum Nachschlagen).
- `laufwerks-info`: Windows-Teile (DeviceIoControl) sind per `cfg(windows)` getrennt; unter Linux läuft die Oberfläche mit Beispieldaten (`src/demo.rs`). Mit `--features screenshot` und `--screenshot bild.png` (Umgebungsvariablen `LI_AUSWAHL`, `LI_TAB`, `LI_TEMPO`, `LI_HOEHE`, `LI_FONTS`) lassen sich so Bildschirmfotos unter Xvfb machen. Ohne Oberfläche: `Laufwerks-Info.exe --bericht datei.txt` bzw. `--tempotest <Buchstabe> <MiB> <Sekunden> datei.txt`. SATA-SMART (ATA-Pass-Through/SMART_RCV_DRIVE_DATA) ist bisher nur mit Beispieldaten getestet, echte Tests liefen nur mit NVMe-Laufwerken.

## Lizenz

MIT (siehe [`LICENSE`](LICENSE)).
