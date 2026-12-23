package scoreboard

import "math/bits"

type mersenne struct {
	state [624]uint32
	index int
}

func newMersenne(seed uint32) *mersenne {
	m := &mersenne{}
	m.initGenrand(19650218)
	key := []uint32{seed}
	i, j := 1, 0
	count := 624
	if len(key) > count {
		count = len(key)
	}
	for ; count > 0; count-- {
		previous := m.state[i-1] ^ (m.state[i-1] >> 30)
		m.state[i] = (m.state[i] ^ (previous * 1664525)) + key[j] + uint32(j)
		i++
		j++
		if i >= 624 {
			m.state[0] = m.state[623]
			i = 1
		}
		if j >= len(key) {
			j = 0
		}
	}
	for count = 623; count > 0; count-- {
		previous := m.state[i-1] ^ (m.state[i-1] >> 30)
		m.state[i] = (m.state[i] ^ (previous * 1566083941)) - uint32(i)
		i++
		if i >= 624 {
			m.state[0] = m.state[623]
			i = 1
		}
	}
	m.state[0] = 0x80000000
	m.index = 624
	return m
}

func (m *mersenne) initGenrand(seed uint32) {
	m.state[0] = seed
	for i := 1; i < 624; i++ {
		previous := m.state[i-1] ^ (m.state[i-1] >> 30)
		m.state[i] = 1812433253*previous + uint32(i)
	}
	m.index = 624
}

func (m *mersenne) next() uint32 {
	if m.index >= 624 {
		for k := 0; k < 624; k++ {
			y := (m.state[k] & 0x80000000) | (m.state[(k+1)%624] & 0x7fffffff)
			value := m.state[(k+397)%624] ^ (y >> 1)
			if y&1 != 0 {
				value ^= 0x9908b0df
			}
			m.state[k] = value
		}
		m.index = 0
	}
	y := m.state[m.index]
	m.index++
	y ^= y >> 11
	y ^= (y << 7) & 0x9d2c5680
	y ^= (y << 15) & 0xefc60000
	y ^= y >> 18
	return y
}

func (m *mersenne) randrange(n int) int {
	k := bits.Len(uint(n))
	for {
		r := int(m.next() >> (32 - uint(k)))
		if r < n {
			return r
		}
	}
}
