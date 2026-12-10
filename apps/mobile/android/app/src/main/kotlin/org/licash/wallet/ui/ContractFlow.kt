package org.licash.wallet.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import org.licash.wallet.sat

/*
 * Where the money of a contract goes, drawn as two columns and the curves
 * between them: what is put in on the left (what she sends, and when the
 * hub's part is known, what it adds), what it becomes on the right. The
 * hub's reserve is not known before a contract opens, so it is never
 * drawn. The picture is pure data ([ContractFlow]) and its geometry
 * ([layout]), to be tested without a screen.
 */

/** What an end of the picture is, which gives its color and its test tag. */
internal enum class FlowEnd(val tag: String) {
    YOU("flow-you"), HUB("flow-hub"), SPEND("flow-spend"), RESERVE("flow-reserve"),
    FEE("flow-fee"), NETWORK("flow-network"), ROOM("flow-room"),
}

/** One end: its `label`, its `amount` in sat. */
internal data class FlowNode(val end: FlowEnd, val label: String, val amount: ULong)

/** `amount` sat going from one end to another. */
internal data class FlowLink(val from: FlowEnd, val to: FlowEnd, val amount: ULong)

/**
 * What goes in (`from`) and where it goes (`to`), as `links`. `note` is
 * said under it when the amounts are not the whole truth.
 */
internal data class ContractFlow(
    val from: List<FlowNode>,
    val to: List<FlowNode>,
    val links: List<FlowLink>,
    val note: String? = null,
)

internal const val FLOW_YOU = "You send"
internal const val FLOW_HUB = "The hub adds"
internal const val FLOW_SPEND = "To spend now"
internal const val FLOW_RESERVE = "Back when it ends"
internal const val FLOW_FEE = "Hub fee"
internal const val FLOW_NETWORK = "Network fee"
internal const val FLOW_ROOM = "Room to receive"

/**
 * What a contract's offer does with a coin of `coin` sat: the hub's `fee`
 * (opening and interest), the `reserve` held for her until it ends, the
 * `funded` part to spend now, and what is left over (less than dust, as no
 * change comes back) to the network's fee. The hub adds `hubPart`, which is
 * her room to receive. Ends of nothing are left out.
 */
internal fun offerFlow(coin: ULong, fee: ULong, reserve: ULong, funded: ULong, hubPart: ULong): ContractFlow {
    val spent = fee + reserve + funded
    val rest = if (coin > spent) coin - spent else 0uL
    val to = listOf(
        FlowNode(FlowEnd.SPEND, FLOW_SPEND, funded),
        FlowNode(FlowEnd.RESERVE, FLOW_RESERVE, reserve),
        FlowNode(FlowEnd.FEE, FLOW_FEE, fee),
        FlowNode(FlowEnd.NETWORK, FLOW_NETWORK, rest),
        FlowNode(FlowEnd.ROOM, FLOW_ROOM, hubPart),
    )
    val from = listOf(FlowNode(FlowEnd.YOU, FLOW_YOU, coin), FlowNode(FlowEnd.HUB, FLOW_HUB, hubPart))
    return ContractFlow(
        from.filter { it.amount > 0uL },
        to.filter { it.amount > 0uL },
        to.map { FlowLink(if (it.end == FlowEnd.ROOM) FlowEnd.HUB else FlowEnd.YOU, it.end, it.amount) }.filter { it.amount > 0uL },
    )
}

/**
 * What a contract of fixed terms does with the coin of `coin` sat that pays
 * it whole: the `price` is the `reserve` held for her (as the hub's terms
 * say, none known if 0) and the hub's fee, the rest of the coin her part,
 * issued back as notes to spend, and the hub adds the rest of its `cap` as
 * room to receive.
 */
internal fun quoteFlow(coin: ULong, price: ULong, cap: ULong, reserve: ULong): ContractFlow {
    val part = if (coin > price) coin - price else 0uL
    val cost = minOf(coin, price)
    val held = minOf(reserve, cost)
    return offerFlow(coin, cost - held, held, part, cap - minOf(cap, part))
}

/**
 * What a first deposit of `deposit` sat does at a hub, `split` as its
 * terms say now: her side only, as the hub's part is not known before it
 * opens. When the hub takes interest, it comes off what she can spend: said
 * so, not drawn.
 */
internal fun depositFlow(deposit: ULong, split: DepositSplit): ContractFlow {
    val to = listOf(
        FlowNode(FlowEnd.SPEND, FLOW_SPEND, split.spend),
        FlowNode(FlowEnd.RESERVE, FLOW_RESERVE, split.reserve),
        FlowNode(FlowEnd.FEE, FLOW_FEE, split.fee),
    ).filter { it.amount > 0uL }
    return ContractFlow(
        listOf(FlowNode(FlowEnd.YOU, FLOW_YOU, deposit)),
        to,
        to.map { FlowLink(FlowEnd.YOU, it.end, it.amount) },
        note = if (split.interest) SPLIT_INTEREST else null,
    )
}

/** An end placed in a column, in dp from the top: its `slot`, and its bar of `bar` height, `barTop` from the top, centered in the slot. */
internal data class Placed(val node: FlowNode, val top: Float, val height: Float, val barTop: Float, val bar: Float)

/** A curve of `width`, from `fromY` on the left column's bar to `toY` on the right's, in the color of its `end`. */
internal data class Ribbon(val end: FlowEnd, val fromY: Float, val toY: Float, val width: Float)

/** A [ContractFlow] placed: its `height` and the two columns, top down, and the curves between them, all in dp. */
internal data class FlowLayout(val height: Float, val left: List<Placed>, val right: List<Placed>, val ribbons: List<Ribbon>)

/** What the layout is made of, in dp: the tallest column's bars share `span`, none thinner than `minBar`, each end at least `minSlot` tall, `gap` apart. */
internal data class FlowSizes(val span: Float = 120f, val minBar: Float = 4f, val minSlot: Float = 44f, val gap: Float = 6f)

private fun column(nodes: List<FlowNode>, scale: Float, sizes: FlowSizes, offset: Float): List<Placed> {
    var top = offset
    return nodes.map { node ->
        val bar = maxOf(node.amount.toFloat() * scale, sizes.minBar)
        val height = maxOf(bar, sizes.minSlot)
        Placed(node, top, height, top + (height - bar) / 2, bar).also { top += height + sizes.gap }
    }
}

private fun heightOf(nodes: List<FlowNode>, scale: Float, sizes: FlowSizes): Float =
    if (nodes.isEmpty()) 0f else column(nodes, scale, sizes, 0f).let { it.last().top + it.last().height }

/**
 * `flow` placed: bars as tall as their amounts (the same scale on both
 * sides, so what goes in is as tall as what comes out) but never thinner
 * than `minBar`, the shorter column centered against the taller. Each curve
 * leaves its source's bar in turn, as wide as its amount, and arrives at the
 * middle of its end's bar.
 */
internal fun layout(flow: ContractFlow, sizes: FlowSizes = FlowSizes()): FlowLayout {
    val most = maxOf(flow.from.sumOf { it.amount.toDouble() }, flow.to.sumOf { it.amount.toDouble() })
    val scale = if (most > 0.0) (sizes.span / most).toFloat() else 0f
    val height = maxOf(heightOf(flow.from, scale, sizes), heightOf(flow.to, scale, sizes))
    val left = column(flow.from, scale, sizes, (height - heightOf(flow.from, scale, sizes)) / 2)
    val right = column(flow.to, scale, sizes, (height - heightOf(flow.to, scale, sizes)) / 2)
    // Each source's curves leave its bar one after the other, in the order of the ends they go to.
    val used = mutableMapOf<FlowEnd, Float>()
    val ribbons = flow.links.mapNotNull { link ->
        val source = left.find { it.node.end == link.from } ?: return@mapNotNull null
        val target = right.find { it.node.end == link.to } ?: return@mapNotNull null
        val width = maxOf(link.amount.toFloat() * scale, 2f)
        val before = used.getOrDefault(link.from, 0f)
        used[link.from] = before + width
        Ribbon(link.to, source.barTop + before + width / 2, target.barTop + target.bar / 2, width)
    }
    return FlowLayout(height, left, right, ribbons)
}

/** The color of an end. */
@Composable
private fun FlowEnd.color(): Color {
    val colors = MaterialTheme.colorScheme
    return when (this) {
        FlowEnd.YOU -> colors.onSurfaceVariant
        FlowEnd.HUB -> colors.hubReserve
        FlowEnd.SPEND -> colors.primary
        FlowEnd.RESERVE -> colors.reserve
        FlowEnd.FEE -> colors.secondary
        FlowEnd.NETWORK -> colors.onchain
        FlowEnd.ROOM -> colors.hubReserve
    }
}

// The columns' widths, as shares of the picture: the curves have the rest.
private const val LEFT = 0.30f
private const val RIGHT = 0.40f
private val BAR = 6.dp
private val GUTTER = 12.dp

/**
 * `flow` drawn: ends as bars with their label and amount (tagged by the end,
 * `flow-spend` and the like), curves between. Said under it, its note.
 */
@Composable
internal fun ContractFlowPicture(flow: ContractFlow, modifier: Modifier = Modifier) {
    if (flow.to.isEmpty()) return
    val placed = layout(flow)
    val colors = MaterialTheme.colorScheme
    val ends = (placed.left + placed.right).associate { it.node.end to it.node.end.color() }
    val ribbonColors = placed.ribbons.map { ends[it.end] ?: colors.outline }
    Column(modifier.fillMaxWidth().padding(vertical = 4.dp)) {
        Box(Modifier.fillMaxWidth().height(placed.height.dp).testTag("contract-flow")) {
            Canvas(Modifier.fillMaxSize()) {
                val dp = density
                val leftEdge = size.width * LEFT
                val rightEdge = size.width * (1f - RIGHT)
                val bar = BAR.toPx()
                for (p in placed.left) {
                    drawRoundRect(ends[p.node.end] ?: Color.Gray, Offset(leftEdge - bar, p.barTop * dp), Size(bar, p.bar * dp), CornerRadius(3.dp.toPx()))
                }
                for (p in placed.right) {
                    drawRoundRect(ends[p.node.end] ?: Color.Gray, Offset(rightEdge, p.barTop * dp), Size(bar, p.bar * dp), CornerRadius(3.dp.toPx()))
                }
                val half = (leftEdge + rightEdge) / 2
                placed.ribbons.forEachIndexed { i, r ->
                    val path = Path().apply {
                        moveTo(leftEdge, r.fromY * dp)
                        cubicTo(half, r.fromY * dp, half, r.toY * dp, rightEdge, r.toY * dp)
                    }
                    drawPath(path, ribbonColors[i].copy(alpha = 0.4f), style = Stroke(width = r.width * dp))
                }
            }
            for (p in placed.left) {
                Column(
                    Modifier.offset(y = p.top.dp).height(p.height.dp).fillMaxWidth(LEFT).padding(end = BAR + GUTTER),
                    verticalArrangement = Arrangement.Center,
                    horizontalAlignment = Alignment.End,
                ) { Said(p.node, TextAlign.End) }
            }
            for (p in placed.right) {
                Column(
                    Modifier.align(Alignment.TopEnd).offset(y = p.top.dp).height(p.height.dp).fillMaxWidth(RIGHT)
                        .padding(start = BAR + GUTTER),
                    verticalArrangement = Arrangement.Center,
                ) { Said(p.node, TextAlign.Start) }
            }
        }
        flow.note?.let {
            Text(
                it,
                modifier = Modifier.padding(top = 4.dp).testTag("flow-note"),
                style = MaterialTheme.typography.bodySmall,
                color = colors.onSurfaceVariant,
            )
        }
    }
}

/** An end's label, and its amount under it. */
@Composable
private fun Said(node: FlowNode, align: TextAlign) {
    Text(node.label, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, textAlign = align)
    Text(sat(node.amount), Modifier.testTag(node.end.tag), style = Amounts, textAlign = align)
}
