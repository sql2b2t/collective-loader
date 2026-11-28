import javafx.animation.KeyFrame
import javafx.animation.KeyValue
import javafx.animation.Interpolator
import javafx.animation.Timeline
import javafx.scene.control.TextField
import javafx.scene.effect.DropShadow
import javafx.scene.paint.Color
import javafx.util.Duration
import java.util.WeakHashMap

object UiMotion {
    var reduceMotion = false
        private set

    private val active = WeakHashMap<TextField, Timeline>()

    fun setReducedMotion(value: Boolean) {
        reduceMotion = value
        if (value) {
            active.forEach { (field, timeline) ->
                timeline.stop()
                field.effect = null
            }
            active.clear()
        }
    }

    fun bindTyping(field: TextField, accent: Color) {
        field.textProperty().addListener { _, _, _ ->
            if (reduceMotion || !field.isFocused) return@addListener
            active.remove(field)?.stop()
            val clear = Color.color(accent.red, accent.green, accent.blue, 0.0)
            val shadow = DropShadow(2.0, clear).apply { spread = 0.0 }
            field.effect = shadow
            val pulse = Timeline(
                KeyFrame(Duration.ZERO,
                    KeyValue(shadow.radiusProperty(), 2.0),
                    KeyValue(shadow.spreadProperty(), 0.0),
                    KeyValue(shadow.colorProperty(), clear)
                ),
                KeyFrame(Duration.millis(35.0),
                    KeyValue(shadow.radiusProperty(), 16.0, Interpolator.EASE_OUT),
                    KeyValue(shadow.spreadProperty(), 0.24, Interpolator.EASE_OUT),
                    KeyValue(shadow.colorProperty(), Color.color(accent.red, accent.green, accent.blue, 0.92), Interpolator.EASE_OUT)
                ),
                KeyFrame(Duration.millis(75.0),
                    KeyValue(shadow.radiusProperty(), 12.0, Interpolator.EASE_OUT),
                    KeyValue(shadow.spreadProperty(), 0.12, Interpolator.EASE_OUT),
                    KeyValue(shadow.colorProperty(), Color.color(accent.red, accent.green, accent.blue, 0.56), Interpolator.EASE_OUT)
                ),
                KeyFrame(Duration.millis(175.0),
                    KeyValue(shadow.radiusProperty(), 2.0, Interpolator.EASE_IN),
                    KeyValue(shadow.spreadProperty(), 0.0, Interpolator.EASE_IN),
                    KeyValue(shadow.colorProperty(), clear, Interpolator.EASE_IN)
                )
            )
            pulse.setOnFinished {
                if (field.effect === shadow) field.effect = null
                if (active[field] === pulse) active.remove(field)
            }
            active[field] = pulse
            pulse.playFromStart()
        }
        field.focusedProperty().addListener { _, _, focused ->
            if (!focused) {
                active.remove(field)?.stop()
                field.effect = null
            }
        }
    }
}
