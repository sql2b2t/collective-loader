import javafx.application.Platform
import javafx.geometry.Pos
import javafx.scene.control.Label
import javafx.scene.control.ListCell
import javafx.scene.image.ImageView
import javafx.scene.image.PixelFormat
import javafx.scene.image.WritableImage
import javafx.scene.layout.HBox
import javafx.scene.layout.Priority
import javafx.scene.layout.StackPane
import javafx.scene.layout.VBox
import javafx.scene.shape.Rectangle
import java.awt.image.BufferedImage
import java.net.URI
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.time.Duration
import java.util.Locale
import java.util.concurrent.CompletableFuture
import java.util.concurrent.Executors
import javax.imageio.ImageIO

class ModResultCell : ListCell<ModEntry>() {
    companion object {
        private val executor=Executors.newFixedThreadPool(4) { task -> Thread(task,"modrinth-icon").apply { isDaemon=true } }
        private val http=HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(10)).followRedirects(HttpClient.Redirect.NORMAL).build()
        private val images=object:LinkedHashMap<String,CompletableFuture<BufferedImage?>>(128,0.75f,true) { override fun removeEldestEntry(eldest:MutableMap.MutableEntry<String,CompletableFuture<BufferedImage?>>?)=size>120 }
        private fun image(url:String):CompletableFuture<BufferedImage?>? {
            if(url.isBlank()) return null
            val uri=runCatching { URI(url) }.getOrNull() ?: return null
            if(uri.scheme!="https" || uri.host !in setOf("cdn.modrinth.com","cdn-raw.modrinth.com")) return null
            return images.getOrPut(url) { CompletableFuture.supplyAsync({
                runCatching {
                    val req=HttpRequest.newBuilder(uri).timeout(Duration.ofSeconds(15)).header("User-Agent","collective-local-launcher/1.0").build()
                    val r=http.send(req,HttpResponse.BodyHandlers.ofInputStream());if(r.statusCode()!=200) { r.body().close();return@runCatching null }
                    val bytes=r.body().use { it.readNBytes(3*1024*1024+1) };if(bytes.size>3*1024*1024)return@runCatching null
                    val input=ImageIO.createImageInputStream(bytes.inputStream()) ?: return@runCatching null
                    input.use { imageInput ->
                        val reader=ImageIO.getImageReaders(imageInput).asSequence().firstOrNull() ?: return@use null
                        try {
                            reader.input=imageInput
                            val width=reader.getWidth(0);val height=reader.getHeight(0)
                            if(width !in 1..4096 || height !in 1..4096 || width.toLong()*height>16_777_216L) return@use null
                            val sample=kotlin.math.ceil(maxOf(width,height)/96.0).toInt().coerceAtLeast(1)
                            reader.read(0,reader.defaultReadParam.apply { setSourceSubsampling(sample,sample,0,0) })
                        } finally { reader.dispose() }
                    }
                }.getOrNull()
            },executor) }
        }
        private fun fxImage(buffer:BufferedImage):WritableImage {
            val w=buffer.width;val h=buffer.height;val image=WritableImage(w,h)
            val pixels=buffer.getRGB(0,0,w,h,null,0,w)
            image.pixelWriter.setPixels(0,0,w,h,PixelFormat.getIntArgbInstance(),pixels,0,w)
            return image
        }
    }
    private val fallback=Label("◆").apply { styleClass.add("mod-icon-fallback") }
    private val icon=ImageView().apply { fitWidth=48.0;fitHeight=48.0;isPreserveRatio=true;isSmooth=true;clip=Rectangle(48.0,48.0).apply { arcWidth=14.0;arcHeight=14.0 } }
    private val iconBox=StackPane(fallback,icon).apply { minWidth=48.0;prefWidth=48.0;minHeight=48.0;prefHeight=48.0;styleClass.add("mod-icon-box") }
    private val title=Label().apply { styleClass.add("mod-title");isWrapText=true;maxWidth=Double.MAX_VALUE }
    private val description=Label().apply { styleClass.add("mod-description");isWrapText=true;maxWidth=Double.MAX_VALUE;maxHeight=Double.MAX_VALUE }
    private val downloads=Label().apply { styleClass.add("mod-downloads") }
    private val textColumn=VBox(3.0,title,description,downloads).apply { maxWidth=Double.MAX_VALUE;minWidth=0.0;HBox.setHgrow(this,Priority.ALWAYS) }
    private val row=HBox(11.0,iconBox,textColumn).apply { alignment=Pos.CENTER_LEFT;maxWidth=Double.MAX_VALUE;minWidth=0.0 }
    init {
        contentDisplay=javafx.scene.control.ContentDisplay.GRAPHIC_ONLY
        row.prefWidthProperty().bind(widthProperty().subtract(26.0))
        row.maxWidthProperty().bind(widthProperty().subtract(26.0))
    }
    override fun updateItem(item:ModEntry?,empty:Boolean) {
        super.updateItem(item,empty);icon.image=null;fallback.isVisible=true
        if(empty || item==null) { graphic=null;return }
        title.text=item.title;description.text=item.description.ifBlank { "Описание отсутствует" };downloads.text=String.format(Locale.ROOT,"%,d загрузок",item.downloads).replace(',', ' ');graphic=row
        val url=item.iconUrl
        image(url)?.thenAccept { buffer -> if(buffer!=null) Platform.runLater { if(!isEmpty && this.item?.iconUrl==url) { icon.image=fxImage(buffer); fallback.isVisible=false } } }
    }
}
