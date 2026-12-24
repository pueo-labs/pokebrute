//! The window layout: a one-line header, the game as the largest element,
//! and a companion panel whose content follows the current activity. See
//! the screen plan in DESIGN.md.

slint::slint! {
    #[edition = "1.19"]
    import { Button, ComboBox, Palette, SpinBox } from "std-widgets.slint";

    export global Theme {
        in-out property <color> background: #0e1416;
        in-out property <color> surface: #172124;
        in-out property <color> surface-header: #1c2729;
        in-out property <color> surface-popover: #1c2729;
        in-out property <color> screen-bg: #070b0c;
        in-out property <color> line: #283538;
        in-out property <color> line-dim: #354447;
        in-out property <color> text: #f4f0df;
        in-out property <color> text-body: #c9d3d2;
        in-out property <color> text-dim: #8fa1a2;
        in-out property <color> text-muted: #6f8284;
        in-out property <color> muted: #2a383b;
        in-out property <color> accent: #e5c15b;
        in-out property <color> accent-dim: #3a3219;
        in-out property <color> accent-bright: #f1d98a;
        in-out property <color> info: #6e9fd4;
        in-out property <color> info-dim: #1a2d44;
        in-out property <color> info-bright: #e4f0fb;
        in-out property <color> success: #5cb85c;
        in-out property <color> warning: #e8a65c;
        in-out property <color> error: #d9534f;
    }

    export struct TeamMember { name: string, level: int, hp: int, max-hp: int, note: string }
    export struct StatBar { label: string, value: int, maximum: int }
    export struct TaskOption { title: string, detail: string, available: bool }
    export struct SaveRow { title: string, detail: string }

    component Caption inherits Text {
        color: Theme.text-dim; font-size: 11px; letter-spacing: 1px;
    }

    component Body inherits Text {
        color: Theme.text-body; font-size: 13px; wrap: word-wrap;
    }

    component Meter inherits Rectangle {
        in property <float> fraction;
        in property <color> fill: Theme.text-dim;
        height: 6px; border-radius: 3px; background: Theme.muted;
        Rectangle {
            x: 0; y: 0; height: parent.height; border-radius: 3px; background: root.fill;
            width: parent.width * max(0, min(1, root.fraction));
        }
    }

    component Card inherits Rectangle {
        background: Theme.surface; border-radius: 10px; border-width: 1px; border-color: Theme.line;
    }

    component StatRow inherits HorizontalLayout {
        in property <string> label;
        in property <int> value;
        in property <int> maximum;
        spacing: 8px;
        Text { text: root.label; width: 85px; color: Theme.text-dim; font-size: 11px; vertical-alignment: center; }
        VerticalLayout {
            alignment: center; horizontal-stretch: 1;
            Meter { fraction: root.value / max(1, root.maximum); fill: root.value == root.maximum ? Theme.accent : Theme.text-dim; }
        }
        Text { text: root.value + " / " + root.maximum; width: 52px; color: Theme.text-body; font-size: 12px; horizontal-alignment: right; vertical-alignment: center; }
    }

    export component App inherits Window {
        title: "PokéBrute";
        preferred-width: 1120px; preferred-height: 700px;
        min-width: 900px; min-height: 600px;
        background: Theme.background;
        default-font-size: 14px;

        in property <image> game-image;
        in property <string> game-line: "Starting your session";
        in property <string> save-line;
        in property <bool> save-warning: false;
        in property <string> owner-text: "You";
        // 0 you, 1 co-player, 2 paused, 3 stopped
        in property <int> owner-kind: 0;
        in property <string> speed-text: "1x";
        in property <bool> failed: false;
        in property <bool> recovering: false;
        in property <bool> closing: false;
        in property <bool> close-failed: false;
        in property <bool> show-hint: true;
        in-out property <bool> help-open: false;
        in-out property <bool> details-open: false;
        in property <string> details-text;
        in property <[TeamMember]> team;
        in property <string> team-note: "Your team appears once the game shows it.";

        // play, tasks, search-setup, task, result
        in-out property <string> panel: "play";
        in property <string> activity-title: "Starting";
        in property <string> activity-text;
        in property <bool> progress-visible: false;
        in property <float> progress: 0;
        in property <string> progress-text;
        in property <[string]> facts;
        in property <[StatBar]> stats;
        in property <string> stats-title;
        in property <string> primary-text: "Take control";
        in property <[TaskOption]> tasks;
        in property <[string]> events;
        in-out property <bool> library-open: false;
        in property <[string]> library-dex: ["Reading the saved revisions."];
        in property <[SaveRow]> library-saves;
        in property <[string]> library-cartridge;

        in property <string> theme-name: "Night";
        in property <bool> theme-dark: true;

        in property <bool> shiny-supported: false;
        in property <bool> choose-starter: false;
        in property <bool> kanto-starters: false;
        in-out property <int> hunt-target: 0;
        in-out property <int> hunt-starter: 0;
        in-out property <int> hunt-budget: 3;
        in-out property <int> hunt-workers: 8;

        callback key-input(int, bool);
        callback release-keys();
        callback focus-game();
        callback toggle-pause();
        callback export-save();
        callback open-library();
        callback force-close();
        callback cycle-speed();
        callback cycle-theme();
        callback choose-task(int);
        callback start-hunt();
        callback take-control();
        callback keep-result();
        callback search-more();
        callback later-result();

        focus-game => { game-input.focus(); }
        init => { Palette.color-scheme = root.theme-dark ? ColorScheme.dark : ColorScheme.light; }
        // The widgets take their colours from the palette, so it follows
        // the theme whenever the theme changes, not only at start.
        changed theme-dark => { Palette.color-scheme = root.theme-dark ? ColorScheme.dark : ColorScheme.light; }

        function key-code(text: string) -> int {
            if text == Key.UpArrow { return 64; }
            if text == Key.DownArrow { return 128; }
            if text == Key.LeftArrow { return 32; }
            if text == Key.RightArrow { return 16; }
            if text == "z" || text == "Z" { return 1; }
            if text == "x" || text == "X" { return 2; }
            if text == Key.Return { return 8; }
            if text == " " { return 4; }
            return 0;
        }

        more-menu := PopupWindow {
            x: root.width - 276px; y: 64px; width: 260px;
            Rectangle {
                background: Theme.surface-popover; border-radius: 10px; border-width: 1px; border-color: Theme.line-dim;
                VerticalLayout {
                    padding: 8px; spacing: 6px;
                    Button { text: "Theme: " + root.theme-name; clicked => { root.cycle-theme(); } }
                    Button { text: "Library and saves"; accessible-label: "Library: what your saved games hold, read only"; clicked => { root.help-open = false; root.library-open = true; root.open-library(); } }
                    Button { text: "Export saved progress"; enabled: !root.failed && !root.closing && !root.recovering; clicked => { root.export-save(); } }
                    Button { text: root.details-open ? "Hide details" : "Show details"; clicked => { root.details-open = !root.details-open; } }
                    Button { text: "Controls help"; clicked => { root.library-open = false; root.help-open = true; } }
                }
            }
        }

        VerticalLayout {
            padding: 16px; spacing: 14px;

            HorizontalLayout {
                height: 44px; spacing: 12px;
                Rectangle { width: 4px; background: Theme.accent; border-radius: 2px; }
                VerticalLayout {
                    alignment: center; horizontal-stretch: 1;
                    Text { text: root.game-line; color: Theme.text; font-size: 16px; font-weight: 600; overflow: elide; }
                    Text { text: root.save-line; color: root.save-warning ? Theme.warning : Theme.text-dim; font-size: 12px; overflow: elide; }
                }
                VerticalLayout {
                    alignment: center;
                    Rectangle {
                        width: 190px; height: 32px; border-radius: 16px; border-width: 1px;
                        background: root.owner-kind == 1 ? Theme.info-dim : root.owner-kind == 0 ? Theme.accent-dim : Theme.muted;
                        border-color: root.owner-kind == 1 ? Theme.info : root.owner-kind == 0 ? Theme.accent : Theme.line-dim;
                        accessible-role: text;
                        accessible-label: "Controller: " + root.owner-text;
                        Text {
                            text: "Controller: " + root.owner-text; font-size: 13px; font-weight: 600;
                            color: root.owner-kind == 1 ? Theme.info-bright : root.owner-kind == 0 ? Theme.accent-bright : Theme.text-body;
                            horizontal-alignment: center; vertical-alignment: center;
                        }
                    }
                }
                Button {
                    text: root.owner-kind == 2 ? "Resume" : "Pause"; width: 92px;
                    accessible-label: root.owner-kind == 2 ? "Resume the game" : "Pause the game";
                    enabled: !root.failed && !root.closing;
                    clicked => { root.toggle-pause(); root.focus-game(); }
                }
                Button {
                    text: root.speed-text; width: 64px;
                    accessible-label: "Game speed. Faster speeds mute audio.";
                    enabled: !root.failed && !root.closing;
                    clicked => { root.cycle-speed(); root.focus-game(); }
                }
                Button { text: "More"; width: 76px; accessible-label: "More: theme, library, export, details, controls help"; clicked => { more-menu.show(); } }
            }

            HorizontalLayout {
                spacing: 16px; vertical-stretch: 1;

                VerticalLayout {
                    horizontal-stretch: 1; spacing: 8px;
                    Rectangle {
                        vertical-stretch: 1; background: Theme.screen-bg; border-radius: 10px;
                        border-width: 1px; border-color: Theme.line;
                        game-input := FocusScope {
                            accessible-role: groupbox;
                            accessible-label: "Game screen. Arrow keys move, Z is A, X is B, Enter is Start, Space is Select.";
                            property <int> game-scale: max(1, min(floor((self.width - 16px) / 160px), floor((self.height - 16px) / 144px)));
                            key-pressed(event) => {
                                if event.modifiers.control || event.modifiers.alt || event.modifiers.meta { return reject; }
                                let code = root.key-code(event.text);
                                if code != 0 { root.key-input(code, true); return accept; }
                                return reject;
                            }
                            key-released(event) => {
                                let code = root.key-code(event.text);
                                if code != 0 { root.key-input(code, false); return accept; }
                                return reject;
                            }
                            focus-lost => { root.release-keys(); }
                            Image {
                                width: parent.game-scale * 160px;
                                height: parent.game-scale * 144px;
                                x: (parent.width - self.width) / 2;
                                y: (parent.height - self.height) / 2;
                                source: root.game-image; image-fit: contain; image-rendering: pixelated;
                            }
                        }
                        if root.help-open: Rectangle {
                            background: Theme.background; border-radius: 10px;
                            VerticalLayout {
                                alignment: center; padding: 48px; spacing: 12px;
                                Text { text: "Controls"; color: Theme.text; font-size: 22px; font-weight: 600; }
                                Body { text: "Keyboard: arrow keys move, Z is A, X is B, Enter is Start, Space is Select. Click the game first so it has keyboard focus."; }
                                Body { text: "Gamepad: d-pad or left stick moves; the east face button is A and the south face button is B."; }
                                Body { text: "While the co-player plays or searches, any key or button takes the controller back at once."; }
                                HorizontalLayout { alignment: start; Button { text: "Got it"; width: 120px; clicked => { root.help-open = false; root.focus-game(); } } }
                            }
                        }
                        if root.library-open: Rectangle {
                            background: Theme.background; border-radius: 10px;
                            accessible-role: groupbox;
                            accessible-label: "Library. Read only.";
                            VerticalLayout {
                                padding: 24px; spacing: 12px;
                                HorizontalLayout {
                                    spacing: 12px;
                                    VerticalLayout {
                                        horizontal-stretch: 1; spacing: 2px;
                                        Text { text: "Library"; color: Theme.text; font-size: 22px; font-weight: 600; }
                                        Body { text: "Read only. Nothing here changes a save, a Pokémon, or a cartridge."; color: Theme.text-dim; font-size: 12px; }
                                    }
                                    VerticalLayout {
                                        alignment: start;
                                        Button { text: "Close"; width: 92px; accessible-label: "Close the library"; clicked => { root.library-open = false; root.focus-game(); } }
                                    }
                                }
                                Flickable {
                                    vertical-stretch: 1;
                                    content-height: library-content.preferred-height;
                                    library-content := VerticalLayout {
                                        width: parent.width; spacing: 8px; alignment: start;
                                        Caption { text: "THIS GAME"; }
                                        for line in root.library-dex: Body { text: line; }
                                        Rectangle { height: 6px; }
                                        Caption { text: "SAVED GAMES"; }
                                        for save in root.library-saves: VerticalLayout {
                                            spacing: 2px;
                                            Text { text: save.title; color: Theme.text; font-size: 14px; font-weight: 600; overflow: elide; }
                                            Body { text: save.detail; font-size: 12px; }
                                        }
                                        Rectangle { height: 6px; }
                                        Caption { text: "TAKING A SAVE TO A CARTRIDGE"; }
                                        for line in root.library-cartridge: Body { text: line; font-size: 12px; }
                                    }
                                }
                            }
                        }
                    }
                    if root.show-hint && !root.help-open && !root.library-open: Text {
                        text: "Arrow keys move. Z is A, X is B, Enter is Start, Space is Select. Click the game to play.";
                        color: Theme.text-muted; font-size: 12px; horizontal-alignment: center;
                    }
                }

                VerticalLayout {
                    width: 340px; spacing: 12px;

                    Card {
                        VerticalLayout {
                            padding: 12px; spacing: 7px;
                            Caption { text: "TEAM"; }
                            if root.team.length == 0: Body { text: root.team-note; color: Theme.text-dim; font-size: 12px; }
                            for member in root.team: HorizontalLayout {
                                spacing: 8px; height: 20px;
                                Text { text: member.name; color: Theme.text; font-weight: 600; horizontal-stretch: 1; overflow: elide; vertical-alignment: center; }
                                if member.note != "": Text { text: member.note; color: Theme.accent; font-size: 12px; vertical-alignment: center; }
                                Text { text: "Lv " + member.level; color: Theme.text-body; font-size: 12px; width: 40px; vertical-alignment: center; }
                                VerticalLayout {
                                    alignment: center; width: 76px;
                                    Meter {
                                        fraction: member.hp / max(1, member.max-hp);
                                        fill: member.hp * 5 <= member.max-hp ? Theme.error : member.hp * 2 <= member.max-hp ? Theme.warning : Theme.success;
                                    }
                                }
                            }
                        }
                    }

                    Card {
                        vertical-stretch: 1;
                        VerticalLayout {
                            padding: 14px; spacing: 9px;

                            if root.panel == "play" || root.panel == "task": VerticalLayout {
                                alignment: start;
                                spacing: 8px;
                                Caption { text: "NOW"; }
                                Text { text: root.activity-title; color: Theme.text; font-size: 20px; font-weight: 600; wrap: word-wrap; }
                                Body { text: root.activity-text; }
                                if root.progress-visible: VerticalLayout {
                                    spacing: 4px;
                                    Meter { fraction: root.progress; }
                                    Text { text: root.progress-text; color: Theme.text-dim; font-size: 12px; }
                                }
                                for fact in root.facts: Body { text: fact; font-size: 12px; color: Theme.text-body; }
                                if root.stats.length > 0: VerticalLayout {
                                    spacing: 5px;
                                    Caption { text: root.stats-title; }
                                    for stat in root.stats: StatRow { label: stat.label; value: stat.value; maximum: stat.maximum; }
                                }
                            }

                            if root.panel == "tasks": VerticalLayout {
                                alignment: start;
                                spacing: 8px;
                                Caption { text: "HAND OVER"; }
                                Body { text: "Choose what the co-player does next. Any key takes the controller back."; }
                                for task[index] in root.tasks: VerticalLayout {
                                    spacing: 3px;
                                    Button { text: task.title; enabled: task.available; clicked => { root.choose-task(index); root.focus-game(); } }
                                    Body { text: task.detail; font-size: 12px; color: Theme.text-dim; }
                                }
                            }

                            if root.panel == "search-setup": VerticalLayout {
                                alignment: start;
                                spacing: 6px;
                                Caption { text: "FIND A STARTER"; }
                                Text { text: "Find a starter"; color: Theme.text; font-size: 20px; font-weight: 600; }
                                Caption { text: "GOAL"; }
                                ComboBox { model: root.shiny-supported ? ["The perfect shiny (15/10/10/10)", "Any shiny", "Best stats in the budget"] : ["Perfect stats (15/15/15/15)", "Best stats in the budget"]; current-index <=> root.hunt-target; }
                                if root.choose-starter: Caption { text: "STARTER"; }
                                if root.choose-starter: ComboBox { model: root.kanto-starters ? ["Charmander", "Squirtle", "Bulbasaur"] : ["Cyndaquil", "Totodile", "Chikorita"]; current-index <=> root.hunt-starter; }
                                Caption { text: "ATTEMPTS"; }
                                ComboBox { model: ["500", "5,000", "50,000", "Until found"]; current-index <=> root.hunt-budget; }
                                Caption { text: "BACKGROUND COPIES"; }
                                HorizontalLayout {
                                    spacing: 8px;
                                    Text { text: "Up to"; color: Theme.text-body; vertical-alignment: center; }
                                    SpinBox { minimum: 1; maximum: 16; value <=> root.hunt-workers; }
                                    Text { text: "at once"; color: Theme.text-body; vertical-alignment: center; }
                                }
                                Body {
                                    font-size: 12px; color: Theme.text-dim;
                                    text: "The co-player walks to the starter, then background copies of your game try different timings. Your save changes only if you keep a result.";
                                }
                            }

                            if root.panel == "result": VerticalLayout {
                                alignment: start;
                                spacing: 8px;
                                Caption { text: "RESULT"; }
                                Text { text: root.activity-title; color: Theme.text; font-size: 20px; font-weight: 600; wrap: word-wrap; }
                                Body { text: root.activity-text; }
                                if root.stats.length > 0: VerticalLayout {
                                    spacing: 5px;
                                    Caption { text: root.stats-title; }
                                    for stat in root.stats: StatRow { label: stat.label; value: stat.value; maximum: stat.maximum; }
                                }
                                for fact in root.facts: Body { text: fact; font-size: 12px; color: Theme.text-body; }
                            }

                            Rectangle { vertical-stretch: 1; }

                            if root.panel == "play" && root.recovering: Button { text: "Resume recovered save"; height: 38px; primary: true; clicked => { root.toggle-pause(); root.focus-game(); } }
                            if root.panel == "play" && root.close-failed: Button { text: "Close using last saved revision"; height: 38px; primary: true; clicked => { root.force-close(); } }
                            if root.panel == "play": Button {
                                text: "Hand over";
                                primary: true;
                                accessible-label: "Hand over: choose a task for the co-player";
                                height: 40px; enabled: !root.failed && !root.closing && !root.recovering;
                                clicked => { root.panel = "tasks"; }
                            }
                            if root.panel == "task": Button { text: root.primary-text; primary: true; height: 40px; clicked => { root.take-control(); root.focus-game(); } }
                            if root.panel == "tasks": Button { text: "Back"; height: 36px; clicked => { root.panel = "play"; } }
                            if root.panel == "search-setup": HorizontalLayout {
                                spacing: 8px;
                                Button { text: "Back"; height: 38px; clicked => { root.panel = "tasks"; } }
                                Button { text: "Start search"; primary: true; accessible-label: "Start the starter search"; height: 38px; horizontal-stretch: 1; clicked => { root.start-hunt(); root.focus-game(); } }
                            }
                            if root.panel == "result": VerticalLayout {
                                spacing: 8px;
                                Button { text: "Keep it in my game"; primary: true; accessible-label: "Keep this starter: replay it and save in your game"; height: 40px; clicked => { root.keep-result(); root.focus-game(); } }
                                HorizontalLayout {
                                    spacing: 8px;
                                    Button { text: "Search more"; height: 36px; horizontal-stretch: 1; clicked => { root.search-more(); root.focus-game(); } }
                                    Button { text: "Not now"; accessible-label: "Not now: leave this result recorded and return to the game"; height: 36px; horizontal-stretch: 1; clicked => { root.later-result(); root.focus-game(); } }
                                }
                            }
                        }
                    }

                    if root.events.length > 0 && (root.panel == "play" || root.panel == "task"): Card {
                        VerticalLayout {
                            padding: 12px; spacing: 4px;
                            Caption { text: "RECENT"; }
                            for event in root.events: Text { text: event; color: Theme.text-body; font-size: 12px; overflow: elide; }
                        }
                    }

                    if root.details-open: Card {
                        VerticalLayout {
                            padding: 12px; spacing: 4px;
                            Caption { text: "DETAILS"; }
                            Text { text: root.details-text; color: Theme.text-dim; font-size: 12px; wrap: word-wrap; }
                        }
                    }
                }
            }
        }
    }
}
