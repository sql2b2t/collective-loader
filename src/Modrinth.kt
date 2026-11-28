import com.google.gson.JsonArray
import com.google.gson.JsonObject
import com.google.gson.JsonParser
import java.net.URI
import java.net.URLEncoder
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.security.MessageDigest
import java.time.Duration
import java.util.Comparator
import java.util.Locale

data class ModEntry(val id:String,val title:String,val description:String,val iconUrl:String,val downloads:Long)
object Modrinth {
    private val http=HttpClient.newBuilder().connectTimeout(Duration.ofSeconds(20)).followRedirects(HttpClient.Redirect.NORMAL).build()
    private val builtin=setOf("P7dR8mSH", "Ha28R6CL") // Fabric API and Fabric Language Kotlin are supplied by the launcher/client.
    private fun enc(s:String)=URLEncoder.encode(s, StandardCharsets.UTF_8)
    private fun value(o:JsonObject,key:String)=o.get(key)?.takeUnless{it.isJsonNull}?.asString.orEmpty()
    private fun get(path:String):String {
        val req=HttpRequest.newBuilder(URI("https://api.modrinth.com/v2$path")).timeout(Duration.ofSeconds(40)).header("User-Agent","collective-local-launcher/1.0 (Modrinth client)").build()
        val result=http.send(req,HttpResponse.BodyHandlers.ofString())
        check(result.statusCode()==200) { "Modrinth HTTP ${result.statusCode()}" }; return result.body()
    }
    fun search(query:String, mc:String, offset:Int=0):List<ModEntry> {
        require(mc in targets.map { it.mc })
        val facets="[[\"project_type:mod\"],[\"categories:fabric\"],[\"versions:$mc\"]]"
        val obj=JsonParser.parseString(get("/search?query=${enc(query)}&facets=${enc(facets)}&limit=40&offset=$offset")).asJsonObject
        return obj.getAsJsonArray("hits").map { it.asJsonObject }.filter { value(it,"client_side")!="unsupported" }.map { ModEntry(value(it,"project_id"),value(it,"title"),value(it,"description"),value(it,"icon_url"),it.get("downloads")?.asLong ?: 0L) }
    }
    private data class File(val name:String,val url:String,val sha512:String,val title:String)
    private fun versions(id:String,mc:String):JsonArray = JsonParser.parseString(get("/project/${enc(id)}/version?loaders=${enc("[\"fabric\"]")}&game_versions=${enc("[\"$mc\"]")}" )).asJsonArray
    private fun digest(path:Path):String { val md=MessageDigest.getInstance("SHA-512");Files.newInputStream(path).use { s-> val b=ByteArray(65536);while(true){val n=s.read(b);if(n<0)break;md.update(b,0,n)} };return md.digest().joinToString(""){"%02x".format(it)} }
    fun install(project:String,mc:String,root:Path,report:(String)->Unit) {
        require(mc in targets.map { it.mc }); require(project.matches(Regex("[A-Za-z0-9]{8}")))
        if(project in builtin) { report("Эта зависимость уже входит в сборку"); return }
        InstallLock.withLock(root) { installLocked(project,mc,root,report) }
    }

    private fun installLocked(project:String,mc:String,root:Path,report:(String)->Unit) {
        val planned=linkedMapOf<String,File>();val visited=mutableSetOf<String>()
        fun visit(id:String,versionId:String?=null) {
            if(id in builtin || !visited.add(id))return
            require(id.matches(Regex("[A-Za-z0-9]{8}"))) { "Некорректный ID зависимости" }
            val ver=if(versionId!=null) JsonParser.parseString(get("/version/${enc(versionId)}")).asJsonObject else versions(id,mc).let { list -> list.firstOrNull { value(it.asJsonObject,"version_type")=="release" } ?: list.firstOrNull() }?.asJsonObject ?: error("Нет совместимой версии мода $id для $mc / Fabric")
            check(value(ver,"project_id")==id && ver.getAsJsonArray("game_versions").any { it.asString==mc } && ver.getAsJsonArray("loaders").any { it.asString=="fabric" }) { "Зависимость $id несовместима с $mc / Fabric" }
            ver.getAsJsonArray("dependencies")?.forEach { e-> val d=e.asJsonObject;if(value(d,"dependency_type")=="required") { val dep=value(d,"project_id");val vid=value(d,"version_id");if(dep.isBlank() && vid.isBlank()) error("Для зависимости мода не указан проект; установи её вручную") else { val resolved=if(dep.isNotBlank()) dep else value(JsonParser.parseString(get("/version/${enc(vid)}")).asJsonObject,"project_id"); visit(resolved,vid.ifBlank { null }) } } }
            val files=ver.getAsJsonArray("files").map{it.asJsonObject};val chosen=files.firstOrNull{it.get("primary")?.asBoolean==true}?:files.firstOrNull()?:error("У мода нет файла")
            val filename=value(chosen,"filename");val sha=value(chosen.getAsJsonObject("hashes"),"sha512");val url=value(chosen,"url")
            require(filename.endsWith(".jar",true)&&filename==Path.of(filename).fileName.toString()&&!filename.contains('\\')&&sha.matches(Regex("[0-9a-fA-F]{128}"))&&url.startsWith("https://")){"Некорректный файл мода"}
            check(filename.lowercase(Locale.ROOT) !in ManagedMods.files.keys){"Файл конфликтует со сборкой: $filename"}
            val old=planned.putIfAbsent(filename.lowercase(Locale.ROOT),File(filename,url,sha.lowercase(),value(ver,"name")));check(old==null || old.sha512==sha.lowercase()){ "Конфликт имён модов: $filename" }
        }
        visit(project)
        val dir=root.resolve(mc).resolve("mods");Files.createDirectories(dir)
        Files.list(dir).use { stream -> stream.filter { Files.isDirectory(it) && it.fileName.toString().startsWith(".modrinth-") }.forEach { deleteTree(it) } }
        fun modId(p:Path):String? = runCatching { java.util.zip.ZipFile(p.toFile()).use { z -> val entry=z.getEntry("fabric.mod.json") ?: return@use null; val obj=JsonParser.parseString(z.getInputStream(entry).bufferedReader().use { it.readText() }).asJsonObject; value(obj,"id").ifBlank { null } } }.getOrNull()
        val existing=Files.list(dir).use { s->s.filter { Files.isRegularFile(it) && it.fileName.toString().endsWith(".jar",true) }.toList() }
        val existingByName=existing.associateBy { it.fileName.toString().lowercase(Locale.ROOT) }
        existing.forEach { path ->
            val filename=path.fileName.toString()
            val managedId=ManagedMods.files[filename.lowercase(Locale.ROOT)]
            if(managedId!=null) check(filename==filename.lowercase(Locale.ROOT) && modId(path)?.lowercase(Locale.ROOT)==managedId) {
                "${path.fileName} конфликтует со встроенным модом $managedId; перемести файл вручную"
            }
        }
        val existingHashes=existing.associateWith { digest(it) }.values.toSet()
        val pending=planned.values.filter { it.sha512 !in existingHashes }
        pending.forEach { file ->
            val collision=existingByName[file.name.lowercase(Locale.ROOT)]
            check(collision==null) { "Файл ${collision?.fileName} уже существует и отличается; переименуй его вручную" }
        }
        val knownIds=existing.mapNotNull { p -> modId(p)?.lowercase(Locale.ROOT)?.let { it to p.fileName.toString() } }.toMap().toMutableMap()
        val staging=Files.createTempDirectory(dir,".modrinth-")
        val committed=mutableListOf<Path>()
        try {
            pending.forEach { f->report("Загрузка: ${f.title}"); val p=staging.resolve(f.name); fetch(f.url,p); check(digest(p)==f.sha512) { "Контрольная сумма не совпала: ${f.name}" } }
            pending.forEach { f ->
                val id=modId(staging.resolve(f.name))?.lowercase(Locale.ROOT)
                if(id!=null) {
                    check(id !in ManagedMods.ids) { "Мод ID $id зарезервирован сборкой" }
                    val old=knownIds.putIfAbsent(id,f.name)
                    check(old==null) { "Мод $id уже установлен в файле $old; удали старую версию вручную" }
                }
            }
            try {
                pending.forEach { f -> val destination=dir.resolve(f.name);Files.move(staging.resolve(f.name),destination);committed.add(destination) }
            } catch(e:Exception) {
                committed.asReversed().forEach { path -> runCatching { Files.deleteIfExists(path) }.onFailure(e::addSuppressed) }
                throw e
            }
        } finally { deleteTree(staging) }
        report(if(pending.isEmpty()) "Мод уже установлен" else "Установлено файлов: ${pending.size}")
    }

    private fun deleteTree(path:Path) {
        if(!Files.exists(path))return
        Files.walk(path).use { stream -> stream.sorted(Comparator.reverseOrder()).forEach { Files.deleteIfExists(it) } }
    }
}
