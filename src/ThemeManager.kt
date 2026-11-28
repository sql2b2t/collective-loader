import javafx.scene.Scene
import javafx.scene.paint.Color
import java.net.URLEncoder
import java.nio.charset.StandardCharsets
import java.util.Properties

data class ThemePalette(val background: String, val surface: String, val accent: String, val text: String)

object ThemeManager {
    private val stylesheet = java.nio.file.Files.createTempFile("collective-theme-", ".css").also { it.toFile().deleteOnExit() }
    const val PINK = "Розовая MD3"
    const val DARK = "Тёмная"
    const val SAKURA = "Сакура"
    const val CUSTOM = "Своя тема"
    private val builtIn = mapOf(
        PINK to ThemePalette("#171319", "#241e25", "#f4b3ce", "#f6eaf0"),
        DARK to ThemePalette("#111318", "#1c1f26", "#a9c7ff", "#e2e7f0"),
        SAKURA to ThemePalette("#21161c", "#302129", "#ffb1c8", "#ffecf1"),
        "Лаванда" to ThemePalette("#15121c", "#221e2c", "#cfbcff", "#ece6f4"),
        "Ирис" to ThemePalette("#12131e", "#1f2030", "#bdc2ff", "#e5e5f5"),
        "Океан" to ThemePalette("#0f141c", "#1b2633", "#9ecaff", "#e0e8f5"),
        "Лёд" to ThemePalette("#0d161b", "#192830", "#8fd3ee", "#dcecf3"),
        "Бирюза" to ThemePalette("#0e1716", "#1b2b29", "#83d5c6", "#dceee9"),
        "Мята" to ThemePalette("#101713", "#1d2b22", "#9bd5aa", "#e0eddf"),
        "Лес" to ThemePalette("#13170e", "#252c1d", "#b2ce8e", "#e5ecd9"),
        "Лайм" to ThemePalette("#16170d", "#2a2c1c", "#c9cf83", "#eaeed5"),
        "Мёд" to ThemePalette("#1b160c", "#302819", "#e9c46b", "#f3e8cf"),
        "Персик" to ThemePalette("#1d140f", "#33251e", "#ffb68c", "#f9e3d6"),
        "Коралл" to ThemePalette("#1e1212", "#342222", "#ffb4a8", "#f8e2df"),
        "Роза" to ThemePalette("#1c1218", "#30212a", "#eeb4d2", "#f4e2ec")
    )
    val names = builtIn.keys.toList() + CUSTOM

    fun selected(props: Properties) = props.getProperty("theme", PINK).takeIf { it in names } ?: PINK
    fun palette(props: Properties): ThemePalette = builtIn[selected(props)] ?: ThemePalette(
        valid(props.getProperty("theme.background"), "#171319"),
        valid(props.getProperty("theme.surface"), "#241e25"),
        valid(props.getProperty("theme.accent"), "#f4b3ce"),
        valid(props.getProperty("theme.text"), "#f6eaf0")
    )
    private fun valid(value: String?, fallback: String) = value?.takeIf { runCatching { Color.web(it); true }.getOrDefault(false) } ?: fallback
    fun hex(color: Color) = "#%02x%02x%02x".format((color.red * 255).toInt(), (color.green * 255).toInt(), (color.blue * 255).toInt())
    fun color(value: String) = Color.web(value)

    fun apply(scene: Scene, props: Properties) {
        val p = palette(props)
        val muted = mix(p.text, p.surface, 0.35)
        val raised = mix(p.surface, p.text, 0.12)
        val selected = mix(p.surface, p.accent, 0.30)
        val onAccent = if (Color.web(p.accent).brightness > 0.62) "#321523" else "#ffffff"
        val css = """
            .app-shell { -fx-background-color: ${p.background}; }
            .content { -fx-background-color: ${p.surface}; }
            .brand, .section-title, .mod-title { -fx-text-fill: ${p.text}; }
            .subtitle, .field-label, .status, .mod-description, .mod-downloads, .mod-placeholder { -fx-text-fill: $muted; }
            .window-button, .nav-button { -fx-text-fill: $muted; }
            .window-button:hover, .nav-button:hover { -fx-background-color: $raised; }
            .nav-selected, .tonal-button, .choice-box .menu-item:focused, .mod-list .list-cell:filled:selected, .combo-box-popup .list-cell:filled:hover, .combo-box-popup .list-cell:filled:selected { -fx-background-color: $selected; -fx-text-fill: ${p.text}; }
            .primary-button, .mainbutton { -fx-background-color: ${p.accent}; -fx-text-fill: $onAccent; }
            .primary-button:hover, .mainbutton:hover { -fx-background-color: ${mix(p.accent, "#ffffff", 0.18)}; }
            .md-input, .text-box, .combo-box-base, .choice-box .context-menu, .combo-box-popup .list-view, .mod-list { -fx-background-color: $raised; -fx-text-fill: ${p.text}; }
            .md-input:focused, .text-box:focused, .combo-box-base:focused { -fx-border-color: ${p.accent}; }
            .choice-box .label, .combo-box .list-cell, .combo-box-popup .list-cell { -fx-text-fill: ${p.text}; }
            .combo-box .arrow, .progress-bar { -fx-accent: ${p.accent}; }
            .progress-bar .track { -fx-background-color: $raised; }
            .tab-pane .tab-header-area .tab-header-background { -fx-background-color: ${p.surface}; }
            .tab-pane .tab { -fx-background-color: transparent; }
            .tab-pane .tab:selected { -fx-background-color: $selected; }
            .tab-pane .tab-label { -fx-text-fill: $muted; }
            .tab-pane .tab:selected .tab-label { -fx-text-fill: ${p.text}; }
            .scroll-pane, .scroll-pane > .viewport, .scroll-pane > .corner { -fx-background-color: transparent; }
            .scroll-pane { -fx-background-insets: 0; -fx-padding: 0; }
            .scroll-pane .scroll-bar { -fx-background-color: transparent; }
            .scroll-pane .scroll-bar:vertical { -fx-pref-width: 9; }
            .scroll-pane .scroll-bar .track { -fx-background-color: transparent; }
            .scroll-pane .scroll-bar .thumb { -fx-background-color: $selected; -fx-background-radius: 8; }
            .scroll-pane .scroll-bar .thumb:hover { -fx-background-color: ${p.accent}; }
            .scroll-pane .scroll-bar .increment-button, .scroll-pane .scroll-bar .decrement-button { -fx-padding: 0; -fx-background-color: transparent; }
            .scroll-pane .scroll-bar .increment-arrow, .scroll-pane .scroll-bar .decrement-arrow { -fx-padding: 0; -fx-shape: ""; }
            .color-picker { -fx-background-color: $raised; -fx-background-radius: 12; -fx-padding: 7 12; -fx-cursor: hand; }
            .color-picker:hover { -fx-background-color: $selected; }
            .color-picker:focused { -fx-border-color: ${p.accent}; -fx-border-radius: 12; }
            .color-picker .label { -fx-text-fill: ${p.text}; }
            .color-picker .arrow { -fx-background-color: ${p.accent}; }
            .color-palette { -fx-background-color: ${p.surface}; -fx-background-radius: 16; -fx-padding: 12; }
            .color-palette .hyperlink { -fx-text-fill: ${p.accent}; }
            .color-palette .color-square:focused, .color-palette .color-square:hover { -fx-border-color: ${p.accent}; }
            .motion-toggle { -fx-text-fill: $muted; }
            .motion-toggle .box { -fx-background-color: $raised; -fx-border-color: $muted; }
            .motion-toggle:selected .box { -fx-background-color: ${p.accent}; -fx-border-color: ${p.accent}; }
            .motion-toggle:selected .mark { -fx-background-color: $onAccent; }
            .motion-toggle:focused .box { -fx-border-color: ${p.accent}; }
        """.trimIndent()
        val previous = scene.root.properties["collective.theme.stylesheet"] as? String
        if (previous != null) scene.root.stylesheets.remove(previous)
        java.nio.file.Files.writeString(stylesheet, css)
        val url = stylesheet.toUri().toString() + "?v=" + System.nanoTime()
        scene.root.stylesheets.add(url)
        scene.root.properties["collective.theme.stylesheet"] = url
        scene.root.applyCss()
    }

    private fun mix(a: String, b: String, amount: Double): String {
        val x = Color.web(a); val y = Color.web(b)
        return hex(Color.color(x.red * (1 - amount) + y.red * amount, x.green * (1 - amount) + y.green * amount, x.blue * (1 - amount) + y.blue * amount))
    }
}
