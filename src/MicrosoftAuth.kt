import com.google.gson.JsonObject
import com.google.gson.JsonParser
import java.net.URI
import java.net.URLEncoder
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.nio.charset.StandardCharsets
import java.time.Duration

data class MicrosoftSession(
    val playerName: String,
    val uuid: String,
    val accessToken: String,
    val xuid: String,
    val clientId: String
)

data class DeviceLogin(val verificationUri: String, val userCode: String, val message: String)

object MicrosoftAuth {
    private val http = HttpClient.newBuilder()
        .connectTimeout(Duration.ofSeconds(20))
        .followRedirects(HttpClient.Redirect.NORMAL)
        .build()

    private fun form(values: Map<String, String>) = values.entries.joinToString("&") {
        URLEncoder.encode(it.key, StandardCharsets.UTF_8) + "=" + URLEncoder.encode(it.value, StandardCharsets.UTF_8)
    }

    private fun request(url: String, body: String? = null, bearer: String? = null): Pair<Int, JsonObject> {
        val builder = HttpRequest.newBuilder(URI(url)).timeout(Duration.ofSeconds(45)).header("Accept", "application/json")
        if (bearer != null) builder.header("Authorization", "Bearer $bearer")
        if (body == null) builder.GET() else builder.header("Content-Type", if (body.startsWith("{")) "application/json" else "application/x-www-form-urlencoded").POST(HttpRequest.BodyPublishers.ofString(body))
        val response = http.send(builder.build(), HttpResponse.BodyHandlers.ofString())
        val json = runCatching { JsonParser.parseString(response.body()).asJsonObject }.getOrElse { JsonObject() }
        return response.statusCode() to json
    }

    private fun requireOk(result: Pair<Int, JsonObject>, step: String): JsonObject {
        val (status, json) = result
        if (status !in 200..299) {
            val message = json.get("error_description")?.asString ?: json.get("errorMessage")?.asString ?: json.get("error")?.asString ?: "HTTP $status"
            error("$step: $message")
        }
        return json
    }

    fun login(clientId: String, onDeviceCode: (DeviceLogin) -> Unit, status: (String) -> Unit): MicrosoftSession {
        require(Regex("[0-9a-fA-F-]{36}").matches(clientId)) { "Укажи корректный Microsoft Application (client) ID." }
        status("Запрос кода Microsoft…")
        val device = requireOk(request(
            "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode",
            form(mapOf("client_id" to clientId, "scope" to "XboxLive.signin offline_access"))
        ), "Microsoft OAuth")
        val deviceCode = device.get("device_code").asString
        var interval = (device.get("interval")?.asLong ?: 5L).coerceAtLeast(1L)
        val expiresAt = System.currentTimeMillis() + (device.get("expires_in")?.asLong ?: 900L) * 1000L
        onDeviceCode(DeviceLogin(device.get("verification_uri").asString, device.get("user_code").asString, device.get("message")?.asString ?: ""))

        var microsoftToken: String? = null
        while (System.currentTimeMillis() < expiresAt && microsoftToken == null) {
            Thread.sleep(interval * 1000L)
            val (code, token) = request(
                "https://login.microsoftonline.com/consumers/oauth2/v2.0/token",
                form(mapOf("client_id" to clientId, "grant_type" to "urn:ietf:params:oauth:grant-type:device_code", "device_code" to deviceCode))
            )
            if (code in 200..299) microsoftToken = token.get("access_token").asString
            else when (token.get("error")?.asString) {
                "authorization_pending" -> Unit
                "slow_down" -> interval += 5L
                "authorization_declined" -> error("Вход Microsoft отменён.")
                "expired_token" -> error("Код Microsoft истёк. Запусти вход заново.")
                else -> requireOk(code to token, "Microsoft OAuth")
            }
        }
        val msa = microsoftToken ?: error("Время ожидания входа Microsoft истекло.")

        status("Вход в Xbox Live…")
        val xblBody = """{"Properties":{"AuthMethod":"RPS","SiteName":"user.auth.xboxlive.com","RpsTicket":"d=$msa"},"RelyingParty":"http://auth.xboxlive.com","TokenType":"JWT"}"""
        val xbl = requireOk(request("https://user.auth.xboxlive.com/user/authenticate", xblBody), "Xbox Live")
        val xblToken = xbl.get("Token").asString
        val userHash = xbl.getAsJsonObject("DisplayClaims").getAsJsonArray("xui")[0].asJsonObject.get("uhs").asString

        status("Проверка Xbox Security Token…")
        val xstsBody = """{"Properties":{"SandboxId":"RETAIL","UserTokens":["$xblToken"]},"RelyingParty":"rp://api.minecraftservices.com/","TokenType":"JWT"}"""
        val xsts = requireOk(request("https://xsts.auth.xboxlive.com/xsts/authorize", xstsBody), "Xbox XSTS")
        val xstsToken = xsts.get("Token").asString
        val xuid = xsts.getAsJsonObject("DisplayClaims").getAsJsonArray("xui")[0].asJsonObject.get("xid")?.asString ?: ""

        status("Вход в Minecraft Services…")
        val minecraft = requireOk(request("https://api.minecraftservices.com/authentication/login_with_xbox", """{"identityToken":"XBL3.0 x=$userHash;$xstsToken"}"""), "Minecraft Services")
        val minecraftToken = minecraft.get("access_token").asString
        val entitlements = requireOk(request("https://api.minecraftservices.com/entitlements/mcstore", bearer = minecraftToken), "Проверка лицензии")
        require(entitlements.getAsJsonArray("items")?.size() ?: 0 > 0) { "На аккаунте не найдена лицензия Minecraft Java Edition." }
        val profile = requireOk(request("https://api.minecraftservices.com/minecraft/profile", bearer = minecraftToken), "Профиль Minecraft")
        return MicrosoftSession(profile.get("name").asString, profile.get("id").asString, minecraftToken, xuid, clientId)
    }
}
