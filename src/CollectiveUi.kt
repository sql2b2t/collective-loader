import javafx.application.Platform
import com.google.gson.JsonParser
import java.util.concurrent.TimeUnit
import javafx.fxml.FXML
import javafx.fxml.FXMLLoader
import javafx.scene.Parent
import javafx.scene.Scene
import javafx.scene.control.*
import javafx.scene.layout.GridPane
import javafx.stage.DirectoryChooser
import javafx.stage.FileChooser
import javafx.stage.Stage
import javafx.stage.StageStyle
import javafx.geometry.Insets
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.Paths
import java.util.Properties
import kotlin.concurrent.thread

object CollectiveUi {
    lateinit var stage: Stage
    private val settingsFile = Paths.get(System.getProperty("user.home"), ".collective-launcher", "launcher.properties")
    val props = Properties()
    var session: MicrosoftSession? = null
    @Volatile var busy = false
    @Volatile var status = "Готов к запуску"
    @Volatile var controller: CollectiveController? = null
    fun start() {
        if (Files.isRegularFile(settingsFile)) runCatching { Files.newInputStream(settingsFile).use { props.load(it) } }
        UiMotion.setReducedMotion(props.getProperty("reduceMotion", "false").toBoolean())
        Platform.startup {
            stage = Stage(StageStyle.TRANSPARENT)
            stage.title = "Collective"
            stage.isResizable = false
            val icon = Paths.get("ui", "icon.png")
            if (Files.exists(icon)) stage.icons.add(javafx.scene.image.Image(icon.toUri().toString()))
            show("install")
            stage.show()
            requestHyprlandFloating()
        }
    }
    private fun requestHyprlandFloating() {
        if (!System.getProperty("os.name").startsWith("Linux", true) || System.getenv("HYPRLAND_INSTANCE_SIGNATURE").isNullOrEmpty()) return
        val width = 420
        val height = 530
        thread(isDaemon=true, name="collective-hyprland-window") {
            repeat(30) {
                try {
                    val proc = ProcessBuilder("hyprctl", "-j", "clients").redirectErrorStream(true).start()
                    val payload = proc.inputStream.bufferedReader().readText()
                    if (!proc.waitFor(2, TimeUnit.SECONDS) || proc.exitValue()!=0) return@thread
                    val match = JsonParser.parseString(payload).asJsonArray.map { it.asJsonObject }.firstOrNull { c ->
                        c.get("pid")?.asLong == ProcessHandle.current().pid() && c.get("title")?.asString == "Collective"
                    }
                    if (match != null) {
                        val address = match.get("address").asString
                        if (!Regex("0x[0-9a-fA-F]+").matches(address)) return@thread
                        fun dispatch(vararg args: String): Boolean {
                            val p=ProcessBuilder("hyprctl", "dispatch", *args).redirectErrorStream(true).start()
                            val output=p.inputStream.bufferedReader().readText().trim()
                            return p.waitFor(2, TimeUnit.SECONDS) && p.exitValue()==0 && output=="ok"
                        }
                        val selector="address:$address"
                        if (dispatch("hl.dsp.window.float({window='$selector',action='set'})")) {
                            dispatch("hl.dsp.window.resize({window='$selector',x=$width,y=$height})")
                        } else {
                            dispatch("setfloating",selector)
                            dispatch("resizewindowpixel","exact $width $height,$selector")
                        }
                        return@thread
                    }
                    Thread.sleep(100)
                } catch (_: Exception) { return@thread }
            }
        }
    }
    fun test() {
        UiMotion.setReducedMotion(true)
        Platform.startup {
            Platform.runLater {
                try {
                    stage = Stage(StageStyle.TRANSPARENT)
                    for (page in listOf("install", "settings", "mods")) {
                        show(page)
                        val c = checkNotNull(controller)
                        if (page == "install") { check(c.products?.items?.size == 3); check(!c.install!!.isDisable) }
                        if (page == "settings") {
                            check(c.servers != null)
                            check(stage.scene.lookup("#reduce-motion") is CheckBox)
                            @Suppress("UNCHECKED_CAST") val selector=stage.scene.lookup("#java-mode") as ComboBox<String>
                            val path=stage.scene.lookup("#java-path") as TextField
                            selector.value="Своя Java";check(!path.isDisable)
                            selector.value="Автопоиск";check(path.isDisable)
                        }
                        stage.show()
                        stage.scene.root.applyCss(); stage.scene.root.layout()
                        if (page == "install") {
                            c.products!!.show(); check(c.products!!.isShowing); c.products!!.hide()
                            val input=checkNotNull(c.pathField)
                            UiMotion.setReducedMotion(false)
                            input.requestFocus()
                            input.text=input.text+"x"
                            check(input.effect is javafx.scene.effect.DropShadow) { "Typing feedback was not applied" }
                            UiMotion.setReducedMotion(true)
                            check(input.effect==null) { "Reduced motion did not clear typing feedback" }
                        }
                        if (page == "mods") {
                            check(c.modVersion!!.items.size==3); c.modVersion!!.show(); check(c.modVersion!!.isShowing); c.modVersion!!.hide()
                            if (System.getProperty("collective.test.mock") == "true") {
                                c.modResults!!.items.setAll(ModEntry("AANobbMI", "Sodium", "A modern rendering engine for Minecraft that greatly improves performance.", "", 120000000), ModEntry("PtjYWJkn", "Sodium Extra", "Extra options for Sodium.", "", 50000000))
                                stage.scene.root.applyCss(); stage.scene.root.layout()
                            }
                        }
                        System.getProperty("collective.test.dir")?.let { dir ->
                            val snap = stage.scene.snapshot(null)
                            val image = java.awt.image.BufferedImage(snap.width.toInt(), snap.height.toInt(), java.awt.image.BufferedImage.TYPE_INT_ARGB)
                            for (yy in 0 until image.height) for (xx in 0 until image.width) image.setRGB(xx, yy, snap.pixelReader.getArgb(xx, yy))
                            javax.imageio.ImageIO.write(image, "png", Paths.get(dir, "$page.png").toFile())
                        }
                        println("UI OK: $page (${stage.scene.width.toInt()}x${stage.scene.height.toInt()})")
                    }
                    stage.close()
                    Platform.exit()
                } catch (e: Throwable) { e.printStackTrace(); kotlin.system.exitProcess(1) }
            }
        }
    }
    fun save() { Files.createDirectories(settingsFile.parent); Files.newOutputStream(settingsFile).use { props.store(it, "Collective") } }
    fun show(page: String) {
        val url = Paths.get("ui", "collective-$page.fxml").toUri().toURL()
        val loader = FXMLLoader(url)
        val root = loader.load<Parent>()
        controller = loader.getController()
        stage.scene = Scene(root).apply { fill = javafx.scene.paint.Color.TRANSPARENT }
        ThemeManager.apply(stage.scene, props)
        stage.sizeToScene()
        var pressX = 0.0; var pressY = 0.0
        var initialWindowX = 0.0; var initialWindowY = 0.0; var dragging = false
        fun interactive(target: javafx.event.EventTarget?): Boolean {
            var node = target as? javafx.scene.Node
            while (node != null) {
                if (node is javafx.scene.control.Control) return true
                node = node.parent
            }
            return false
        }
        root.setOnMousePressed { event ->
            dragging = event.button == javafx.scene.input.MouseButton.PRIMARY && event.sceneY < 42.0 && !interactive(event.target)
            if (dragging) {
                pressX = event.screenX; pressY = event.screenY
                initialWindowX = stage.x; initialWindowY = stage.y
            }
        }
        root.setOnMouseDragged { event ->
            if (dragging && event.isPrimaryButtonDown) {
                stage.x = initialWindowX + (event.screenX - pressX)
                stage.y = initialWindowY + (event.screenY - pressY)
            }
        }
        root.setOnMouseReleased { dragging = false }
    }
    fun report(text: String) { status = text; Platform.runLater { controller?.refresh() } }
    fun error(text: String) { Platform.runLater { Alert(Alert.AlertType.ERROR, text, ButtonType.OK).apply { title = "Collective"; headerText = null; initOwner(stage) }.showAndWait() } }
}

class CollectiveController {
    @FXML lateinit var welcomer: Label
    @FXML lateinit var installTab: Button
    @FXML lateinit var settingsTab: Button
    @FXML var modsTab: Button? = null
    @FXML var modVersion: ComboBox<String>? = null
    @FXML var modQuery: TextField? = null
    @FXML var modResults: ListView<ModEntry>? = null
    @FXML var modInstall: Button? = null
    private var searchGeneration = 0
    private var searchOffset = 0
    private var lastQuery = ""
    private var lastVersion = ""
    @FXML var modMore: Button? = null
    @FXML lateinit var progressBar: ProgressBar
    @FXML var heroIcon: javafx.scene.image.ImageView? = null
    @FXML var products: ComboBox<String>? = null
    @FXML var pathField: TextField? = null
    @FXML var install: Button? = null
    @FXML var servers: ChoiceBox<String>? = null
    @FXML var link: Button? = null
    @FXML var usernameField: TextField? = null
    @FXML var welcomer1: Label? = null
    @FXML var welcomer11: Label? = null
    private var nameInput: TextField? = null
    private var javaInput: TextField? = null
    private var javaMode: ComboBox<String>? = null
    private var javaBrowse: Button? = null
    private var reduceMotionToggle: CheckBox? = null

    @FXML fun initialize() {
        val accent = ThemeManager.color(ThemeManager.palette(CollectiveUi.props).accent)
        listOfNotNull(pathField, modQuery).forEach { UiMotion.bindTyping(it, accent) }
        installTab.setOnAction { CollectiveUi.show("install") }
        settingsTab.setOnAction { CollectiveUi.show("settings") }
        modsTab?.setOnAction {
            products?.value?.let { CollectiveUi.props.setProperty("version",it) }
            pathField?.text?.trim()?.takeIf { it.isNotEmpty() }?.let { CollectiveUi.props.setProperty("directory",Paths.get(it).toAbsolutePath().normalize().toString()) }
            runCatching { CollectiveUi.save() }.onFailure { CollectiveUi.error(it.message ?: "Не удалось сохранить настройки") }
            CollectiveUi.show("mods")
        }
        modVersion?.let { box ->
            box.items.setAll(targets.map { it.mc }); box.value=CollectiveUi.props.getProperty("version", "1.21.11").takeIf { it in box.items } ?: "1.21.11"
            box.setOnAction { CollectiveUi.props.setProperty("version",box.value); runCatching { CollectiveUi.save() }; searchMods() }
            modResults?.setCellFactory { ModResultCell() }
            modResults?.placeholder = Label("Нет результатов — попробуй другой запрос").apply { styleClass.add("mod-placeholder") }
            modResults?.selectionModel?.selectedItemProperty()?.addListener { _,_,item -> modInstall?.isDisable = item==null || CollectiveUi.busy }
            searchMods()
        }
        products?.let { box ->
            box.items.setAll(targets.map { it.mc })
            box.value = CollectiveUi.props.getProperty("version", "1.21.11").takeIf { it in box.items } ?: "1.21.11"
        }
        pathField?.text = CollectiveUi.props.getProperty("directory", Paths.get(System.getProperty("user.home"), ".collective-launcher").toString())
        servers?.let { old ->
            val grid = old.parent as GridPane
            grid.children.remove(old)
            val oldLabel = grid.children.filterIsInstance<Label>().firstOrNull()
            oldLabel?.text = "Ник"
            nameInput = TextField(CollectiveUi.props.getProperty("username", "Player")).also { it.styleClass.add("text-box"); UiMotion.bindTyping(it, accent); grid.add(it, 1, 0) }
            val autoLabel="Автопоиск"; val customLabel="Своя Java"
            javaMode=ComboBox<String>().also { box ->
                box.id="java-mode";box.items.setAll(autoLabel,customLabel)
                box.value=if(CollectiveUi.props.getProperty("javaMode","auto")=="custom") customLabel else autoLabel
                box.maxWidth=Double.MAX_VALUE;box.styleClass.add("java-selector");grid.add(box,1,1)
            }
            javaInput=TextField(CollectiveUi.props.getProperty("java", "")).also { it.id="java-path";it.promptText="Путь к java";it.styleClass.add("text-box");UiMotion.bindTyping(it, accent);grid.add(it,1,2) }
            val javaLabel=Label("Java");val pathLabel=Label("Путь");listOf(javaLabel,pathLabel).forEach { it.styleClass.add("field-label") }
            grid.add(javaLabel,0,1);grid.add(pathLabel,0,2)
            javaBrowse=Button("…").also { choose ->
                choose.styleClass.add("tonal-button");grid.add(choose,2,2)
                choose.setOnAction { val f=FileChooser();f.title="Выбрать Java";f.showOpenDialog(CollectiveUi.stage)?.let { javaInput?.text=it.absolutePath } }
            }
            fun updateJavaMode() { val custom=javaMode?.value==customLabel;javaInput?.isDisable=!custom;javaBrowse?.isDisable=!custom;pathLabel.isDisable=!custom }
            javaMode?.setOnAction { updateJavaMode() };updateJavaMode()
            grid.hgap = 6.0; grid.vgap = 4.0; grid.padding = Insets(0.0, 0.0, 3.0, 0.0)
            val theme = ComboBox<String>().apply { items.setAll(ThemeManager.names); value=ThemeManager.selected(CollectiveUi.props); maxWidth=Double.MAX_VALUE }
            grid.add(Label("Тема").apply { styleClass.add("field-label") },0,3); grid.add(theme,1,3)
            theme.setOnAction { CollectiveUi.props.setProperty("theme",theme.value); CollectiveUi.save(); ThemeManager.apply(CollectiveUi.stage.scene,CollectiveUi.props) }
            val palette=ThemeManager.palette(CollectiveUi.props)
            listOf("background" to palette.background,"surface" to palette.surface,"accent" to palette.accent,"text" to palette.text).forEachIndexed { index, (key,color) ->
                val picker=ColorPicker(ThemeManager.color(color)); picker.accessibleText="Цвет $key"
                grid.add(Label(listOf("Фон","Панель","Акцент","Текст")[index]).apply { styleClass.add("field-label") },0,index+4);grid.add(picker,1,index+4)
                picker.setOnAction { CollectiveUi.props.setProperty("theme.$key",ThemeManager.hex(picker.value));CollectiveUi.props.setProperty("theme",ThemeManager.CUSTOM);theme.value=ThemeManager.CUSTOM;CollectiveUi.save();ThemeManager.apply(CollectiveUi.stage.scene,CollectiveUi.props) }
            }
            reduceMotionToggle=CheckBox("Уменьшить движение").apply {
                id="reduce-motion"
                isSelected=UiMotion.reduceMotion
                styleClass.add("motion-toggle")
                grid.add(this,0,11,3,1)
                setOnAction {
                    UiMotion.setReducedMotion(isSelected)
                    CollectiveUi.props.setProperty("reduceMotion",isSelected.toString())
                    runCatching { CollectiveUi.save() }.onFailure { CollectiveUi.error(it.message ?: "Не удалось сохранить настройку") }
                }
            }
            val clientId=TextField(CollectiveUi.props.getProperty("microsoft.clientId","")).apply { promptText="Microsoft Application Client ID";styleClass.add("text-box");UiMotion.bindTyping(this, accent) }
            grid.add(clientId,0,8,3,1)
            val login=Button("Войти через Microsoft").apply { styleClass.add("tonal-button") };grid.add(login,0,9,3,1)
            login.setOnAction {
                CollectiveUi.props.setProperty("microsoft.clientId",clientId.text.trim());CollectiveUi.save();login.isDisable=true
                thread(isDaemon=true) { try { CollectiveUi.session=MicrosoftAuth.login(clientId.text.trim(),{ device -> Platform.runLater { Alert(Alert.AlertType.INFORMATION,"Открой ${device.verificationUri} и введи код: ${device.userCode}",ButtonType.OK).apply { initOwner(CollectiveUi.stage);headerText="Вход Microsoft" }.show();runCatching { java.awt.Desktop.getDesktop().browse(java.net.URI(device.verificationUri)) } } },CollectiveUi::report);CollectiveUi.report("Вход: ${CollectiveUi.session!!.playerName}") } catch(e:Exception) { CollectiveUi.error(e.message ?: "Ошибка входа") } finally { Platform.runLater { login.isDisable=false } } }
            }
            val logout=Button("Выйти из Microsoft").apply { styleClass.add("tonal-button") };grid.add(logout,0,10,3,1);logout.setOnAction { CollectiveUi.session=null;CollectiveUi.report("Локальный режим") }
        }
        link?.isDisable = true; usernameField?.isDisable = true
        welcomer1?.text = "Авторизация и привязка Discord отключены."
        welcomer11?.text = "Локальный режим"
        refresh()
    }
    fun refresh() {
        welcomer.text = CollectiveUi.status
        welcomer.tooltip = Tooltip(CollectiveUi.status)
        progressBar.progress = if (CollectiveUi.busy && !UiMotion.reduceMotion) ProgressBar.INDETERMINATE_PROGRESS else 0.0
        progressBar.isDisable = !CollectiveUi.busy
        install?.isDisable = CollectiveUi.busy
    }
    @FXML fun searchMods() { searchOffset=0; searchPage(false) }
    @FXML fun moreMods() { searchPage(true) }
    private fun searchPage(append:Boolean) {
        val version=modVersion?.value ?: return
        val query=modQuery?.text.orEmpty().trim()
        if (append && (query!=lastQuery || version!=lastVersion)) { searchOffset=0; searchPage(false); return }
        val offset=if(append) searchOffset else 0
        val generation=++searchGeneration
        modMore?.isDisable=true; welcomer.text="Поиск модов…"
        thread(isDaemon=true) {
            try {
                val found=Modrinth.search(query,version,offset)
                Platform.runLater {
                    if(generation==searchGeneration) {
                        if(append) modResults?.items?.addAll(found) else modResults?.items?.setAll(found)
                        lastQuery=query; lastVersion=version; searchOffset=offset+40
                        modMore?.isDisable=found.isEmpty()
                        welcomer.text=if(modResults?.items.isNullOrEmpty()) "Моды не найдены" else "Показано: ${modResults?.items?.size}"
                    }
                }
            } catch(e:Exception) { Platform.runLater { if(generation==searchGeneration) { welcomer.text="Ошибка поиска: ${e.message}"; modMore?.isDisable=false } } }
        }
    }
    @FXML fun installMod() {
        val entry=modResults?.selectionModel?.selectedItem ?: return; val version=modVersion?.value ?: return
        val root=Paths.get(CollectiveUi.props.getProperty("directory", Paths.get(System.getProperty("user.home"), ".collective-launcher").toString())).toAbsolutePath().normalize()
        CollectiveUi.busy=true; modInstall?.isDisable=true; CollectiveUi.report("Установка ${entry.title}…")
        thread(isDaemon=true) { try { Modrinth.install(entry.id,version,root) { CollectiveUi.report(it) }; CollectiveUi.report("Установлено: ${entry.title}") } catch(e:Exception) { CollectiveUi.report("Ошибка установки"); CollectiveUi.error(e.message ?: e.toString()) } finally { CollectiveUi.busy=false; Platform.runLater { modInstall?.isDisable=false; CollectiveUi.controller?.refresh() } } }
    }
    @FXML fun onDisposeButtonClick() { CollectiveUi.stage.isIconified = true }
    @FXML fun onExitButtonClick() { Platform.exit() }
    @FXML fun onClickDiscord() { }
    @FXML fun onLink() { }
    @FXML fun onPathClick() { val chooser=DirectoryChooser(); chooser.title="Каталог установки"; chooser.showDialog(CollectiveUi.stage)?.let { pathField?.text=it.absolutePath } }
    @FXML fun onSave() {
        val name = nameInput?.text.orEmpty().trim()
        val java = javaInput?.text.orEmpty().trim()
        if (!Regex("[A-Za-z0-9_]{3,16}").matches(name)) { CollectiveUi.error("Имя игрока должно содержать от 3 до 16 латинских букв, цифр или символов _."); return }
        val mode=if(javaMode?.value=="Своя Java") "custom" else "auto"
        if(mode=="custom" && java.isEmpty()) { CollectiveUi.error("Выбери исполняемый файл Java."); return }
        CollectiveUi.props.setProperty("username", name); CollectiveUi.props.setProperty("java", java); CollectiveUi.props.setProperty("javaMode",mode); CollectiveUi.props.remove("clientJar")
        reduceMotionToggle?.let { CollectiveUi.props.setProperty("reduceMotion",it.isSelected.toString()) }
        runCatching { CollectiveUi.save(); CollectiveUi.report("Настройки сохранены"); CollectiveUi.show("install") }.onFailure { CollectiveUi.error(it.message ?: "Ошибка сохранения") }
    }
    @FXML fun onInstall() {
        if (CollectiveUi.busy) return
        val version=products?.value ?: return; val target=targets.first { it.mc==version }
        val dir=pathField?.text.orEmpty().trim(); if (dir.isEmpty()) { CollectiveUi.error("Укажи каталог установки."); return }
        val root=Paths.get(dir).toAbsolutePath().normalize()
        val user=CollectiveUi.props.getProperty("username", "Player")
        val javaMode=CollectiveUi.props.getProperty("javaMode","auto")
        val preferredJava=CollectiveUi.props.getProperty("java", "")
        val client=Paths.get("client-jars", "collective-$version.jar")
        CollectiveUi.props.setProperty("version", version); CollectiveUi.props.setProperty("directory", root.toString())
        try { CollectiveUi.save() } catch(e:Exception) { CollectiveUi.error(e.message ?: "Ошибка сохранения"); return }
        CollectiveUi.busy=true; CollectiveUi.report("Подготовка Minecraft $version")
        thread(isDaemon=true) {
            try { CollectiveUi.report("Поиск Java ${target.java}…"); val selectedJava=if(javaMode=="custom") JavaLocator.custom(target.java,preferredJava) else JavaLocator.find(target.java); CollectiveUi.report("Java: $selectedJava"); run(target,root,user,selectedJava.toString(),client,CollectiveUi.session,CollectiveUi::report) { CollectiveUi.report("Minecraft запущен") } }
            catch(e:Exception) { val cause=e.cause ?: e; CollectiveUi.report("Ошибка запуска"); CollectiveUi.error(cause.message ?: cause.toString()) }
            finally { CollectiveUi.busy=false; Platform.runLater { CollectiveUi.controller?.refresh() } }
        }
    }
}
