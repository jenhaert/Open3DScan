use super::*;
use WorkflowStage::*;

type Text = (&'static str, &'static str);
#[derive(Clone, Copy)]
pub(crate) struct Item {
    pub id: Tool,
    pub icon: Icon,
    pub label: Text,
    pub tip: Text,
}
macro_rules! tools {
 ($($id:ident $icon:ident $de:literal $en:literal $help:literal $hint:literal;)*) => {
 #[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
 pub(crate) enum Tool { $($id,)* }
 impl Tool {
 pub fn key(self) -> &'static str { match self { $(Self::$id => stringify!($id),)* } }
 pub fn item(self) -> Item { match self { $(Self::$id => Item{id:self,icon:Icon::$icon,label:($de,$en),tip:($help,$hint)},)* } }
 }
 pub(super) const ALL: &[Tool] = &[$(Tool::$id,)*];
 };
}
// Keys are persisted. Keep them stable when translating or regrouping tools.
tools! {
 BoxPick BoxSelect "Rechteck" "Rectangle" "Rechteck über Punkte ziehen" "Drag a rectangle over points";
 Lasso LassoSelect "Lasso" "Lasso" "Freie Auswahl zeichnen" "Draw a freeform selection";
 Brush BrushSelect "Pinsel" "Brush" "Punkte mit dem Pinsel auswählen" "Paint a point selection";
 Selection Markers "Punkte & Marker" "Points & markers" "Markierungen und Punkte im Modell auswählen" "Select markers and points in the model";
 Invert Refresh "Umkehren" "Invert" "Punktauswahl umkehren" "Invert point selection";
 Clear Reset "Aufheben" "Clear" "Punktauswahl aufheben" "Clear point selection";
 DeletePoints Trash "Punkte löschen" "Delete points" "Ausgewählte Punkte entfernen" "Remove selected points";
 DeleteMarkers Trash "Marker löschen" "Delete markers" "Ausgewählte Marker entfernen" "Remove selected markers";
 Outliers LaserLines "Ausreißer entfernen" "Remove outliers" "Statistische Ausreißer mit der eingestellten Grenze entfernen" "Remove outliers using the inspector threshold";
 Floor Align "Boden entfernen" "Remove floor" "Bodenebene bestimmen und entfernen" "Detect and remove the floor plane";
 Islands Grid "Inseln" "Islands" "Isolierte Bereiche nach Größe filtern" "Filter isolated components by size";
 Quality Eye "Qualitätsfilter" "Quality filter" "Messpunkte nach Qualität filtern" "Filter points by scan quality";
 Smooth Mesh "Ganzes Netz glätten" "Smooth mesh" "Taubin-Glättung mit den Netz-Einstellungen anwenden" "Apply the current Taubin smoothing preset";
 Coordinates Align "Koordinaten" "Coordinates" "Werkzeuge für das Weltkoordinatensystem öffnen" "Open world alignment controls";
 Base Markers "Drei Punkte" "Three points" "Drei Punkte auf der Grundfläche wählen" "Pick three points on the base";
 Transform Edit "Verschieben" "Transform" "Feinrotation und Verschiebung einstellen" "Fine rotation and translation";
 Multi Follow "Multi-Scan" "Multi-scan" "Scans paarweise ausrichten und verbinden" "Align and merge scan pairs";
 Register Refresh "Registrieren" "Register" "Scans automatisch registrieren" "Automatically register scans";
 Merge Mesh "Vereinen" "Merge" "Ausgerichtete Scans zusammenführen" "Merge aligned scans";
 Generate Mesh "Vernetzen" "Build mesh" "Netz mit den aktuellen Zielwerten berechnen" "Reconstruct using the current mesh goals";
 Precision Focus "Präzision" "Precision" "Präzisionsrekonstruktion öffnen" "Open precision reconstruction";
 Reconstruct LaserLines "Rekonstruktion" "Reconstruct" "Erweiterte Rekonstruktion einstellen" "Configure advanced reconstruction";
 Fill Refresh "Löcher automatisch schließen" "Auto-fill holes" "Alle passenden Löcher mit den Reparaturwerten schließen" "Fill all matching holes using repair settings";
 Manual LassoSelect "Löcher füllen" "Pick holes" "Lochrand wählen und Vorschau prüfen" "Select a boundary and inspect the preview";
 Decimate Grid "Vereinfachen" "Simplify" "Dreiecksanzahl reduzieren" "Reduce triangle count";
 Paint BrushSelect "Pinsel glätten" "Smooth brush" "Noch nicht verfügbar" "Not available yet";
 Features Markers "Merkmale" "Features" "Geometriemerkmale untersuchen" "Inspect geometric features";
 Variants FolderOpen "Varianten" "Variants" "Gespeicherte Varianten verwalten" "Manage saved variants";
 Deviation Metrology "Abweichungen" "Deviation" "Netzabweichungen untersuchen" "Inspect mesh deviations";
 Bake Texture "UV berechnen" "Bake texture" "UV-Atlas und Textur für das aktive Netz berechnen" "Compute atlas and texture for the selected mesh";
 UV Eye "UV-Vorschau" "UV preview" "Textur anzeigen" "Show textured shading";
 Color Texture "Punktfarben" "Vertex colors" "Farben der Eckpunkte anzeigen" "Show vertex colors";
 Matcap Mesh "Matcap" "Matcap" "Oberflächendetails hervorheben" "Inspect surface detail";
 Solid Grid "Einfarbig" "Solid" "Ohne Textur anzeigen" "Show without texture";
 Cylinder Metrology "Zylinder" "Cylinder" "Zum Messen einen Wandpunkt anklicken" "Pick a wall point to measure a cylinder";
 Plane Grid "Ebene" "Plane" "Ebene an das Objekt anpassen" "Fit a plane to the object";
 Sphere Focus "Kugel" "Sphere" "Kugel an das Objekt anpassen" "Fit a sphere to the object";
 Cone Align "Kegel" "Cone" "Kegel an das Objekt anpassen" "Fit a cone to the object";
 Section LaserLines "Querschnitt" "Section" "Schnitt mit Achse und Versatz aus dem Inspektor erstellen" "Slice using inspector axis and offset";
 Fit Focus "Einpassen" "Fit view" "Aktives Objekt im Bild zentrieren" "Frame the active object";
 FitCylinder Metrology "Zylinder fitten" "Fit cylinder" "Zylinder an die Geometrie anpassen" "Fit a cylinder to the object";
 Datum Align "Bezug 3-2-1" "Datum 3-2-1" "Bezugssystem ausrichten" "Align to datum";
 Heatmap Texture "Farbkarte" "Heatmap" "Abweichung zur Referenz anzeigen" "Map deviations from a reference";
 ImportCad FolderOpen "CAD importieren" "Import CAD" "STEP-Referenz importieren" "Import STEP reference";
 Reports FolderOpen "Messberichte" "Reports" "Zylindermessungen anzeigen" "Inspect cylinder measurements";
 Grid Grid "Raster" "Grid" "Bodenraster umschalten" "Toggle floor grid";
 Undo Undo "Rückgängig" "Undo" "Letzte Änderung zurücknehmen" "Undo the last change";
 Redo Redo "Wiederholen" "Redo" "Änderung erneut anwenden" "Redo the change";
 ResetView Reset "Kamera zurücksetzen" "Reset camera" "Standardansicht wiederherstellen" "Restore the default camera";
}
use Tool::*;
pub(super) struct Group(pub Text, pub &'static [Tool], pub &'static [Tool]);
// Primary tiles, followed by catalog-only entries. Variants belong to their parent.
pub(super) fn groups(stage: WorkflowStage) -> &'static [Group] {
    match stage {
        Edit => &[
            Group(
                ("Auswahl", "Selection"),
                &[BoxPick, Selection],
                &[Invert, Clear, DeletePoints, DeleteMarkers],
            ),
            Group(
                ("Bereinigen", "Cleanup"),
                &[Outliers, Floor],
                &[Islands, Quality],
            ),
            Group(("Oberfläche", "Surface"), &[Smooth], &[]),
        ],
        Align => &[
            Group(
                ("Bezugssystem", "Reference"),
                &[Coordinates, Base, Transform],
                &[],
            ),
            Group(
                ("Registrierung", "Registration"),
                &[Multi, Register, Merge],
                &[],
            ),
        ],
        Mesh => &[
            Group(("Aufbau", "Build"), &[Generate, Precision], &[Reconstruct]),
            Group(("Reparatur", "Repair"), &[Fill, Manual], &[]),
            Group(
                ("Oberfläche", "Surface"),
                &[Smooth, Decimate, Paint],
                &[Features],
            ),
        ],
        Texture => &[
            Group(("Texturierung", "Mapping"), &[Bake], &[]),
            Group(("Darstellung", "Shading"), &[UV], &[]),
        ],
        Metrology => &[
            Group(("Messung", "Measure"), &[Cylinder, Plane], &[]),
            Group(
                ("Analyse", "Analysis"),
                &[Section, Deviation, Reports],
                &[Heatmap, Datum, ImportCad],
            ),
            Group(("Ergebnisse", "Results"), &[Variants], &[]),
        ],
        _ => &[],
    }
}
impl Tool {
    pub fn variants(self) -> &'static [Self] {
        match self {
            BoxPick => &[Lasso, Brush],
            UV => &[Color, Matcap, Solid],
            Plane => &[Sphere, FitCylinder, Cone],
            _ => &[],
        }
    }
    pub fn stage(self) -> Option<WorkflowStage> {
        WorkflowStage::ALL.into_iter().find(|&stage| {
            groups(stage).iter().any(|g| {
                g.1.iter()
                    .chain(g.2)
                    .any(|&t| t == self || t.variants().contains(&self))
            })
        })
    }
}
